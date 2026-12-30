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
phrase.addEventListener('input', preview);
document.querySelector('#invitation').hidden = reset.hidden = false;
reset.addEventListener('click', () => {
  phrase.value = phrase.defaultValue;
  preview();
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
