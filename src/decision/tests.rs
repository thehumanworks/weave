use super::*;
use crate::model::DataType;
use proptest::prelude::*;
use serde_json::json;

fn arm(id: &str, threshold: f64) -> Arm {
    Arm {
        id: id.into(),
        name: format!("Review {id}"),
        description: format!("Check for {id} issues."),
        threshold: Probability::new(threshold).unwrap(),
    }
}

fn example() -> Decision {
    Decision::Model {
        format: DataType::Text,
        arms: vec![arm("z", 0.5), arm("a", 0.25)],
        top_k: None,
        fallback: None,
        timeout_ms: None,
    }
}

const REPLY: &str = r#"{
  "model":"gpt-6-luna",
  "answers":[
    {"name":"z","type":"predicate","probability":0.5},
    {"name":"a","type":"predicate","probability":0.9}
  ],
  "usage":{"input_tokens":42,"output_tokens":0,"total_tokens":42}
}"#;

#[test]
fn selection_agrees_with_tlc() {
    let cases = include_str!("../../formal/branch/selection.tsv");
    assert_eq!(cases.lines().count(), 162);
    for line in cases.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let half = |i: usize| fields[i].parse::<f64>().unwrap() / 2.;
        let arms = ["z", "a", "m"]
            .into_iter()
            .enumerate()
            .map(|(i, id)| arm(id, half(i + 4)))
            .collect::<Vec<_>>();
        let scores = arms
            .iter()
            .enumerate()
            .map(|(i, a)| (a.id.clone(), Probability::new(half(i + 1)).unwrap()))
            .collect();
        let k = match fields[0] {
            "all" => None,
            n => Some(n.parse().unwrap()),
        };
        let trace = select(&arms, k, None, scores).unwrap();
        let want = if fields[7] == "-" { "" } else { fields[7] };
        assert_eq!(trace.selected.join(","), want, "{line}");
    }
}

proptest! {
    #[test]
    fn selection_matches_pairwise_rank(
        values in prop::collection::vec((0u8..=10, 0u8..=10), 1..40),
        limit in prop::option::of(1usize..40),
        fallback in any::<bool>(),
    ) {
        let k = limit.map(|n| n.min(values.len()));
        let arms: Vec<_> = values.iter().enumerate()
            .map(|(i, &(_, t))| arm(&format!("review{i}"), f64::from(t) / 10.)).collect();
        let scores = arms.iter().zip(&values).map(|(a, &(s, _))|
            (a.id.clone(), Probability::new(f64::from(s) / 10.).unwrap())).collect();
        let t = select(&arms, k, fallback.then_some("review0"), scores).unwrap();
        let mut want = Vec::new();
        for (i, &(s, threshold)) in values.iter().enumerate() {
            let ahead = values.iter().enumerate().filter(|&(j, &(other, min))|
                other >= min && (other > s || other == s && j < i)).count();
            if s >= threshold && ahead < k.unwrap_or(values.len()) {
                want.push(arms[i].id.clone());
            }
        }
        if want.is_empty() && fallback { want.push("review0".into()); }
        prop_assert_eq!(t.selected, want);
        prop_assert_eq!(t.reasons.len(), arms.len());
    }
}

#[test]
fn if_is_local_and_strict_even_on_recovery() -> Result<()> {
    for (pointer, input, answer) in [
        ("", "false", "false"),
        ("/a~1b/0/~0", r#"{"a/b":[{"~":true}]}"#, "true"),
    ] {
        let config = Decision::If {
            pointer: pointer.into(),
        };
        let trace = evaluate(&config, input, &AtomicBool::new(false))?;
        assert_eq!(trace.selected, [answer]);
        assert_eq!(trace, evidence(&config, input, answer)?);
        trace.validate(&config, input)?;
        for invalid in ["null", "1", "{}", r#""true""#, r#"{"x":true,"x":false}"#] {
            assert!(evaluate(&config, invalid, &AtomicBool::new(false)).is_err());
        }
        assert!(
            evidence(
                &config,
                input,
                if answer == "true" { "false" } else { "true" }
            )
            .is_err()
        );
        assert!(evidence(&config, input, r#""true""#).is_err());
    }
    let config = Decision::If {
        pointer: "/x".into(),
    };
    assert!(evaluate(&config, r#"{"x":true,"x":false}"#, &AtomicBool::new(false)).is_err());
    assert!(evaluate(&example(), "", &AtomicBool::new(true)).is_err());
    Ok(())
}

#[test]
fn saved_selection_and_reasons_must_follow_the_original_scores() -> Result<()> {
    let config = example();
    let trace = evidence(&config, "ticket", REPLY)?;
    assert_eq!(trace.selected, ["z", "a"]);
    let saved: Trace = serde_json::from_str(&serde_json::to_string(&trace)?)?;
    saved.validate(&config, "ticket")?;
    for change in [
        |t: &mut Trace| t.selected.reverse(),
        |t: &mut Trace| t.reasons.clear(),
        |t: &mut Trace| t.model = None,
        |t: &mut Trace| {
            t.scores.remove("z");
        },
        |t: &mut Trace| {
            t.scores.insert("z".into(), Probability::new(0.49).unwrap());
        },
    ] {
        let mut changed = saved.clone();
        change(&mut changed);
        assert!(changed.validate(&config, "ticket").is_err());
    }
    Ok(())
}

#[test]
fn malformed_or_incomplete_answers_never_route_to_fallback() {
    let mut config = example();
    let Decision::Model { fallback, .. } = &mut config else {
        unreachable!()
    };
    *fallback = Some("z".into());
    let second = json!({"name":"a","type":"predicate","probability":0.9});
    let first = json!({"name":"z","type":"predicate","probability":0.5});
    for answers in [
        json!([]),
        json!([first]),
        json!([second, first]),
        json!([first, first]),
        json!([first, second, second]),
        json!([first,{"type":"refusal","name":"a"}]),
        json!([first,{"type":"score","name":"a","probability":0.8}]),
        json!([first,{"type":"predicate","name":null,"probability":0.8}]),
        json!([first,{"type":"predicate","name":"a"}]),
        json!([first, ["a", "predicate", 0.8]]),
    ] {
        let reply = json!({"model":MODEL,"answers":answers}).to_string();
        assert!(evidence(&config, "", &reply).is_err(), "{reply}");
    }
    for invalid in [
        "-0.1",
        "1.001",
        "1e999",
        "null",
        "true",
        "NaN",
        r#"{"$serde_json::private::Number":"0.5"}"#,
        r#""sensitive""#,
        r#"0,"probability":0.5"#,
    ] {
        let err = evidence(&config, "", &REPLY.replace("0.5", invalid)).unwrap_err();
        assert!(!format!("{err:#}").contains("sensitive"));
    }
    assert!(evidence(&config, "", &REPLY.replace(MODEL, "other")).is_err());
}

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
};

const FIXTURE_KEY: &str = "weave-test-key";

fn receive(socket: &TcpStream) -> Result<serde_json::Value> {
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut reader = BufReader::new(socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        ensure!(reader.read_line(&mut headers)? > 0, "missing request");
    }
    let headers = headers.to_ascii_lowercase();
    assert!(headers.starts_with("post /v1/decisions http/1.1\r\n"));
    assert!(headers.contains("content-type: application/json\r\n"));
    assert!(headers.contains("authorization: bearer weave-test-key\r\n"));
    let size = headers
        .lines()
        .find_map(|s| s.strip_prefix("content-length: "))
        .context("missing length")?
        .parse::<usize>()?;
    let mut body = vec![0; size];
    reader.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

fn exchange(
    timeout: Duration,
    serve: impl FnOnce(&mut TcpStream, &AtomicBool) -> Result<()> + Send,
) -> Result<Result<String>> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let url = format!("http://{}/v1/decisions", listener.local_addr()?);
    let cancel = AtomicBool::new(false);
    let input = r#"{"ticket":12345678901234567890123}"#;
    let Decision::Model { arms, .. } = example() else {
        unreachable!()
    };
    let body = request(&arms, input)?;
    thread::scope(|scope| {
        let server = scope.spawn(|| -> Result<()> {
            listener.set_nonblocking(true)?;
            let start = std::time::Instant::now();
            let mut stream = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(3) =>
                    {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            stream.set_nonblocking(false)?;
            let data = receive(&stream)?;
            assert_eq!(data["model"], MODEL);
            assert_eq!(data["input"], input);
            let questions = data["questions"].as_array().unwrap();
            assert_eq!(questions.len(), arms.len());
            for (q, arm) in questions.iter().zip(&arms) {
                assert_eq!(q["type"], "predicate");
                assert_eq!(q["name"], arm.id);
                let text = q["instructions"].as_str().unwrap();
                assert!(text.contains(&arm.name) && text.contains(&arm.description));
            }
            serve(&mut stream, &cancel)
        });
        let result = transport::post(&url, FIXTURE_KEY, body, Some(timeout), &cancel);
        server.join().unwrap()?;
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        Ok(result)
    })
}

#[test]
fn loopback_request_and_offline_recovery() -> Result<()> {
    let reply = exchange(Duration::from_secs(3), |socket, _| {
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{REPLY}",
            REPLY.len()
        )?;
        Ok(())
    })??;
    let trace = evidence(&example(), "", &reply)?;
    assert_eq!(trace.selected, ["z", "a"]);
    trace.validate(&example(), "")?;
    Ok(())
}

#[test]
fn http_failures_are_redacted_with_no_redirect_or_retry() -> Result<()> {
    for status in [307, 401, 429, 503] {
        let err = exchange(Duration::from_secs(2), |socket,_| {
            write!(socket, "HTTP/1.1 {status} Failure\r\nLocation: /other\r\nContent-Length: {}\r\n\r\n{FIXTURE_KEY}", FIXTURE_KEY.len())?;
            Ok(())
        })?.unwrap_err();
        assert_eq!(format!("{err:#}"), format!("Decisions HTTP {status}"));
    }
    Ok(())
}

#[test]
fn stalled_body_closes_on_cancellation_or_deadline() -> Result<()> {
    for cancel_now in [true, false] {
        let timeout = if cancel_now {
            Duration::from_secs(30)
        } else {
            Duration::from_millis(300)
        };
        let err = exchange(timeout, |socket, cancel| {
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{{")?;
            cancel.store(cancel_now, Ordering::Relaxed);
            // Cancelling before the client reads the partial response can
            // close TCP with a reset. Both that and EOF prove disconnection.
            match socket.read(&mut [0; 1]) {
                Ok(n) => assert_eq!(n, 0),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => (),
                Err(e) => return Err(e.into()),
            }
            Ok(())
        })?
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            if cancel_now {
                "cancelled"
            } else {
                "Decisions request timed out"
            }
        );
    }
    Ok(())
}
