const phrase = document.querySelector('#phrase');
const reset = document.querySelector('#reset');
const copy = document.querySelector('#copy');

// The distribution page sits beside the archives. Inside a bundle there are no download links.
const downloads = document.querySelectorAll('.downloads a[download]');
if (downloads.length) {
  const local = location.protocol === 'file:';
  if (local) downloads.forEach(link => link.removeAttribute('href'));
  document.querySelector('#acquire').textContent = local
    ? 'Find these archives one folder above this guide, in the folder containing docs.'
    : 'Download the archive for your machine.';
}

function preview() {
  // Match tr and wc in the example's C locale, and sed's prefix on every line.
  const upper = phrase.value.replace(/[a-z]/g, letter => letter.toUpperCase());
  const heading = '# ' + upper.replaceAll('\n', '\n# ');
  const words = (phrase.value.match(/[^ \t\n\r\v\f]+/g) || []).length;
  document.querySelector('#heading').textContent = heading;
  document.querySelector('#count').textContent = words;
  document.querySelector('#result').textContent = JSON.stringify({ heading: heading + '\n', words }, null, 2);
}

phrase.readOnly = false;
preview();
// Replay the wires so an edit visibly travels to both cards and then the join.
const live = document.querySelector('#live');
function send() {
  preview();
  live.querySelectorAll('.w.on, .port.on').forEach(part => part.getAnimations({ subtree: false }).forEach(a => { a.cancel(); a.play(); }));
}
phrase.addEventListener('input', send);
document.querySelector('#invitation').hidden = reset.hidden = false;
reset.addEventListener('click', () => {
  phrase.value = phrase.defaultValue;
  send();
  phrase.focus();
});

if (navigator.clipboard?.writeText) {
  let timer;
  const restore = () => { copy.textContent = 'Copy'; };
  copy.hidden = false;
  document.querySelector('.toolbar').addEventListener('change', restore);
  copy.addEventListener('click', async () => {
    const setup = document.querySelector('input[name="setup"]:checked').value;
    const selected = document.querySelector(`.${setup} code`);
    try {
      await navigator.clipboard.writeText(selected.textContent);
      copy.textContent = 'Copied!';
    } catch {
      window.getSelection().selectAllChildren(selected);
      copy.textContent = 'Selected';
    }
    clearTimeout(timer);
    timer = setTimeout(restore, 2000);
  });
}

// The hero illustrates a run of examples/review.json. No command or agent is started.
const calm = matchMedia('(prefers-reduced-motion: reduce)');
const play = document.querySelector('#play');
const retry = document.querySelector('#retry');
const runStatus = document.querySelector('#run-status');
const marks = { ready: '·', pending: '…', running: '▶', succeeded: '✓', failed: '!', blocked: '!' };
let turn = 0;

function set(name, state, note = '', time = 0) {
  const card = document.querySelector('#n-' + name);
  card.style.setProperty('--t', time + 'ms');
  card.dataset.state = state;
  card.querySelector('.st').textContent = marks[state] + ' ' + state;
  card.querySelector('.note').textContent = note;
}
const wire = (name, on) => document.querySelectorAll(`#stage [data-w="${name}"]`).forEach(part => part.classList.toggle('on', on));
const say = text => { runStatus.textContent = text; };
const canRetry = yes => { retry.setAttribute('aria-disabled', String(!yes)); retry.classList.toggle('go', yes); play.classList.toggle('go', !yes); };
// Resolves to false when a newer run has replaced this one.
const wait = (ms, mine) => new Promise(done => setTimeout(() => done(mine === turn), calm.matches ? 0 : ms));

async function runAll() {
  const mine = ++turn;
  canRetry(false);
  ['d1', 'd2', 'j1', 'j2'].forEach(name => wire(name, false));
  ['claude', 'codex', 'pi'].forEach(name => set(name, 'pending'));
  set('diff', 'running', '', 500);
  say('diff is running.');
  if (!await wait(500, mine)) return;
  set('diff', 'succeeded');
  wire('d1', true); wire('d2', true);
  if (!await wait(280, mine)) return;
  set('claude', 'running', '', 900); set('codex', 'running', '', 2000);
  say('claude and codex run in parallel.');
  if (!await wait(900, mine)) return;
  set('claude', 'succeeded');
  wire('j1', true);
  set('pi', 'pending', 'waiting for codex');
  say('claude succeeded. pi waits for codex.');
  if (!await wait(1100, mine)) return;
  set('codex', 'failed', 'attempt 1');
  set('pi', 'blocked', 'needs codex');
  say('codex failed, so pi is blocked. Retry codex to continue.');
  canRetry(true);
}

async function retryCodex() {
  if (retry.getAttribute('aria-disabled') === 'true') return;
  const mine = ++turn;
  canRetry(false);
  set('diff', 'succeeded', 'kept'); set('claude', 'succeeded', 'kept');
  set('codex', 'running', 'attempt 2', 1100); set('pi', 'pending', 'waiting for codex');
  say('Only codex runs again. diff and claude are kept.');
  if (!await wait(1100, mine)) return;
  set('codex', 'succeeded', 'attempt 2');
  wire('j2', true);
  if (!await wait(280, mine)) return;
  set('pi', 'running', 'joins both reviews', 800);
  say('pi has both reviews and is running.');
  if (!await wait(800, mine)) return;
  set('pi', 'succeeded', 'joins both reviews');
  say('Retry complete. codex and pi ran. diff and claude were kept.');
}

document.querySelector('#keys').hidden = false;
play.classList.add('go');
const announce = action => () => { runStatus.setAttribute('aria-live', 'polite'); action(); };
play.addEventListener('click', announce(runAll));
retry.addEventListener('click', announce(retryCodex));
if (!calm.matches) {
  const seen = new IntersectionObserver(entries => {
    if (!entries.some(entry => entry.isIntersecting)) return;
    seen.disconnect();
    if (!turn) runAll();
  }, { threshold: 0.3 });
  seen.observe(document.querySelector('#stage .graph'));
}

// The guide is a workflow too. The section being read is running and earlier ones have succeeded.
const steps = [...document.querySelectorAll('.step')];
let queued = false;
function progress() {
  queued = false;
  const line = innerHeight * 0.6;
  const end = scrollY + innerHeight >= document.documentElement.scrollHeight - 4;
  let current;
  for (const step of steps) {
    const box = step.getBoundingClientRect();
    const state = end || box.bottom < line ? 'succeeded' : box.top < line ? 'running' : 'pending';
    if (state === 'running') current = step.id;
    if (step.dataset.state === state) continue;
    step.dataset.state = state;
    step.querySelector('.state').textContent = marks[state] + ' ' + state;
  }
  document.querySelectorAll('.keybar a').forEach(link => {
    if (link.hash === '#' + current) link.setAttribute('aria-current', 'true');
    else link.removeAttribute('aria-current');
  });
}
const queue = () => { if (!queued) { queued = true; requestAnimationFrame(progress); } };
addEventListener('scroll', queue, { passive: true });
addEventListener('resize', queue);
progress();
