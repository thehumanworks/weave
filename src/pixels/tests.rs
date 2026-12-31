use super::*;

const SIZE: Size = Size {
    cols: 100,
    rows: 36,
    pixel_width: 1000,
    pixel_height: 720,
};

#[test]
fn decode_kitty_frame_and_check_cell_alignment() {
    let mut scene = Scene {
        cards: vec![Card {
            x: 2,
            y: 2,
            w: 22,
            h: 5,
            selected: true,
            accent: 0xaadeff,
            ports: vec![(23, 4)],
            badge: 2..6,
            tag: 10..18,
        }],
        wires: vec![Wire {
            points: vec![(23, 4), (32, 4), (32, 14), (64, 14)],
            color: 0xcc8844,
        }],
    };
    // Keep this fixture large enough for continuation packets.
    scene.cards.extend([(0, 0), (94, 30)].map(|(x, y)| Card {
        x,
        y,
        w: 2,
        h: 2,
        ..Card::default()
    }));
    let mut out = Vec::new();
    assert!(Pixels::default().paint(&mut out, &scene, SIZE, (1, 3, 96, 32)));
    let frame = std::str::from_utf8(&out).unwrap();
    let mut chunks = frame
        .strip_prefix("\x1b[4;2H")
        .unwrap()
        .split_terminator("\x1b\\")
        .peekable();
    let mut bytes = Vec::new();
    while let Some(chunk) = chunks.next() {
        let (control, data) = chunk
            .strip_prefix("\x1b_G")
            .unwrap()
            .split_once(';')
            .unwrap();
        let last = chunks.peek().is_none();
        if bytes.is_empty() {
            assert!(!last, "fixture should exercise continuation APCs");
            assert_eq!(
                control,
                format!(
                    "a=T,t=d,f=32,o=z,i={},p=1,q=1,C=1,z=-1,s=960,v=640,c=96,r=32,m=1",
                    image_id()
                )
            );
        } else {
            assert_eq!(control, if last { "m=0" } else { "m=1" });
        }
        assert!(data.len() <= 4096);
        assert!(last || !data.contains('='));
        STANDARD.decode_vec(data, &mut bytes).unwrap();
    }
    let rgba = sirocco::decompress(Format::Zlib, &bytes, 960 * 640 * 4).unwrap();
    assert_eq!(rgba.len(), 960 * 640 * 4);
    let pixel = |x: usize, y: usize| {
        let i = (y * 960 + x) * 4;
        &rgba[i..i + 4]
    };
    assert_eq!(pixel(0, 0), &[21, 21, 21, 255]); // overview fills full cells
    assert_eq!(pixel(30, 0), &[10, 10, 10, 255]); // background
    assert_eq!(pixel(120, 10), pixel(30, 0)); // clear canvas
    assert_eq!(pixel(75, 90), &[40, 20, 22, 255]); // selected face
    assert_eq!(pixel(25, 90), &[255, 65, 73, 255]); // selected border
    assert_eq!(pixel(50, 42), pixel(25, 90)); // solid badge
    assert_eq!(pixel(155, 50), pixel(75, 90)); // no line through loop tag
    assert_eq!(pixel(235, 90), pixel(30, 0)); // port hole
    assert_eq!(pixel(238, 90), &[170, 222, 255, 255]); // port ring
    assert_eq!(pixel(325, 190), &[204, 136, 68, 255]); // vertical run
    assert_eq!(pixel(325, 90), pixel(30, 0)); // rounded corner
}

#[test]
fn reuse_only_the_current_placement_and_delete_only_our_image() {
    let mut pixels = Pixels::default();
    let mut out = vec![];
    let mut scene = Scene::default();
    let rect = (0, 0, 10, 8);
    assert!(pixels.paint(&mut out, &scene, SIZE, rect));
    out.clear();
    assert!(pixels.paint(&mut out, &scene, SIZE, rect));
    assert!(out.is_empty());
    scene.wires.push(Wire {
        points: vec![(i32::MIN, 3), (i32::MAX, 3)],
        color: 0xffffff,
    });
    let frame = render(&scene, SIZE, rect).unwrap();
    for x in [0, 99] {
        assert_eq!(frame.pixel(x, 70).unwrap().red(), 255);
    }
    let zoom = Size {
        pixel_width: 1200,
        ..SIZE
    };
    for (size, canvas) in [(SIZE, rect), (zoom, rect), (zoom, (1, 0, 10, 8))] {
        assert!(pixels.paint(&mut out, &scene, size, canvas));
        assert!(!out.is_empty());
        out.clear();
    }
    assert!(!pixels.paint(&mut out, &scene, zoom, (u16::MAX, 0, 10, 8)));
    pixels.clear(&mut out);
    assert_eq!(
        out,
        format!("\x1b_Ga=d,d=I,i={},q=2\x1b\\", image_id()).as_bytes()
    );
    for extent in [0, u16::MAX] {
        let size = Size {
            pixel_width: extent,
            pixel_height: extent,
            ..SIZE
        };
        assert!(render(&scene, size, (0, 0, size.cols, size.rows)).is_none());
    }
}

#[test]
fn crop_includes_every_card_and_cable_at_the_right_cell() {
    let mut scene = Scene {
        cards: vec![Card {
            x: 20,
            y: 5,
            w: 22,
            h: 5,
            selected: true,
            ..Card::default()
        }],
        wires: vec![],
    };
    assert_eq!(scene.bounds(70, 40), Some((20, 5, 22, 5)));
    let mut out = vec![];
    assert!(Pixels::default().paint(&mut out, &scene, SIZE, (3, 2, 70, 25)));
    let data = String::from_utf8(out).unwrap();
    assert!(data.starts_with("\x1b[8;24H"));
    assert!(data.contains("s=220,v=100,c=22,r=5,"));
    scene.wires.push(Wire {
        points: vec![(i32::MIN, 6), (i32::MAX, 6)],
        color: 0xff0000,
    });
    assert_eq!(scene.bounds(70, 40), Some((0, 5, 70, 5)));
    let clipped = render(&scene, SIZE, scene.bounds(70, 25).unwrap()).unwrap();
    assert_eq!(clipped.pixel(30, 30).unwrap().red(), 255);
    assert_eq!(clipped.pixel(250, 50).unwrap().green(), 20);
    assert!(Scene::default().bounds(70, 25).is_none());
}
