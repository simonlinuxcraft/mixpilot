const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const win = window.__TAURI__.window?.getCurrentWindow?.();
let info = { can_send: false, email: '', info: '', log: '' };
let kind = 'bug';
let busy = false;
const texts = { bug: '', idea: '', fb: '' };
const KINDS = {
  bug: ['Was ist passiert?', 'Zum Beispiel: Nach dem Einstecken des Headsets ist der Chat-Kanal stumm, obwohl Discord läuft.'],
  idea: ['Was soll Mixpilot können?', 'Zum Beispiel: ein eigener Kanal für Musik oder ein Preset für Streams.'],
  fb: ['Was möchtest du loswerden?', 'Was gefällt dir, was stört dich?'],
};

const flag = (id) => $(id).getAttribute('aria-pressed') === 'true';
const report = () => ({
  kind,
  description: kind === 'idea' ? '' : $('text').value,
  errors: kind === 'bug' ? $('errors').value : '',
  wish: kind === 'idea' ? $('text').value : '',
  email: $('email').value,
  include_info: kind === 'bug' && flag('info'),
  include_log: kind === 'bug' && flag('log'),
  info: info.info,
  log: info.log,
});

function show(view) {
  $('form').hidden = view !== 'form';
  $('done').hidden = view !== 'done';
  $('fail').hidden = view !== 'fail';
  $('footer').hidden = view !== 'form';
  // the clicked button is gone now, the heading takes the focus so the result is read out
  $(view).querySelector('h2')?.focus();
}

function paintPreview() {
  const parts = [];
  if (flag('info')) parts.push('--- System ---\n' + info.info);
  if (flag('log')) parts.push(t('--- Protokoll ---') + '\n' + (info.log || t('(leer)')));
  $('preview').textContent = parts.join('\n\n') || t('Nur deine Texte.');
}

function sync() {
  const short = $('text').value.trim().length < 5;
  $('send').disabled = short || busy;
  $('footer-note').textContent = short ? t('Schreib ein paar Worte, dann lässt sich senden.') : info.can_send ? t('Strg + Enter sendet') : t('Öffnet dein Mailprogramm, Empfänger {0}', info.email);
}

function pop(btn, box, open, labels) {
  $(box).hidden = !open;
  $(btn).setAttribute('aria-expanded', String(open));
  $(btn).textContent = t(labels[+open]);
}
const POPS = [['peek', 'preview', ['Ansehen', 'Ausblenden']], ['way', 'privacy', ['Wohin genau?', 'Weniger']]];
const closePops = () => POPS.forEach(([btn, box, labels]) => pop(btn, box, false, labels));
for (const [btn, box, labels] of POPS) $(btn).addEventListener('click', () => pop(btn, box, $(box).hidden, labels));

function showErrors(open) {
  pop('add-errors', 'errors', open, [$('errors').value.trim() ? 'Fehlermeldung anzeigen' : '+ Fehlermeldung einfügen', 'Fehlermeldung ausblenden']);
}

function setKind(next) {
  texts[kind] = $('text').value;
  kind = next;
  const order = Object.keys(KINDS);
  $('kind').style.setProperty('--i', order.indexOf(kind));
  for (const b of $('kind').children) b.setAttribute('aria-pressed', String(b.dataset.kind === kind));
  const [label, example] = KINDS[kind];
  $('text-label').textContent = t(label);
  $('text').placeholder = t(example);
  $('text').value = texts[kind];
  $('attach').hidden = kind !== 'bug';
  $('add-errors').hidden = kind !== 'bug';
  if (kind !== 'bug') $('errors').hidden = true;
  else showErrors($('add-errors').getAttribute('aria-expanded') === 'true');
  $('support-card').hidden = kind !== 'fb';
  closePops();
  sync();
}
for (const b of $('kind').children) b.addEventListener('click', () => { setKind(b.dataset.kind); $('text').focus(); });

for (const id of ['info', 'log']) {
  $(id).addEventListener('click', () => {
    $(id).setAttribute('aria-pressed', String(!flag(id)));
    paintPreview();
  });
}
// "Systeminfos an Fehlerberichte hängen" in the settings: both start switched on
invoke('get_config').then((c) => {
  if (c?.motion) document.documentElement.dataset.motion = c.motion;
  if (!c?.bug_attach) return;
  for (const id of ['info', 'log']) $(id).setAttribute('aria-pressed', 'true');
  paintPreview();
}, () => {});
// the report proxy answers with short English codes
const PROXY_REASONS = {
  'rate-limited': 'Schon 5 Berichte in der letzten Stunde, versuch es später noch mal',
  'rate-limited-all': 'Heute sind schon zu viele Berichte eingegangen, versuch es morgen noch mal',
  'upstream rejected': 'Der Dienst für Fehlerberichte hat den Bericht nicht angenommen',
  'upstream error': 'Der Dienst für Fehlerberichte ist gerade nicht erreichbar',
  'server error': 'Der Dienst für Fehlerberichte ist gerade nicht erreichbar',
};
// Enter in the email field would submit the form and reload the window, losing what was typed
$('form').addEventListener('submit', (e) => e.preventDefault());
$('add-errors').addEventListener('click', () => {
  showErrors($('errors').hidden);
  if (!$('errors').hidden) $('errors').focus();
});
// the error banner in the main window hands over its message
function prefillErrors(text) {
  if (!text || $('errors').value.includes(text)) return;
  $('errors').value = [$('errors').value.trim(), text].filter(Boolean).join('\n');
  $('add-errors').setAttribute('aria-expanded', 'true');
  setKind('bug');
  // a report already sent or failed: back to the form, the new error is the next report
  if ($('form').hidden) show('form');
}
$('text').addEventListener('input', sync);
$('text').addEventListener('keydown', (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') send();
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') closePops();
});
$('win-close').addEventListener('click', () => win?.close());
$('cancel').addEventListener('click', () => win?.close());
$('close-done').addEventListener('click', () => win?.close());
for (const id of ['support', 'support-done']) $(id).addEventListener('click', () => invoke('open_support').catch(console.error));
if (win) {
  const square = async () => document.documentElement.classList.toggle('square', (await win.isMaximized()) || (await win.isFullscreen()));
  square();
  win.onResized(square);
}
$('back').addEventListener('click', () => { show('form'); $('text').focus(); });
$('again').addEventListener('click', () => {
  $('text').value = '';
  $('errors').value = '';
  showErrors(false);
  sync();
  show('form');
  $('text').focus();
});
const mail = () => invoke('mail_bug_report', { report: report() }).catch((e) => {
  $('fail-text').textContent = String(e);
  $('mail-addr').textContent = info.email;
  show('fail');
});
$('mail').addEventListener('click', mail);

async function send() {
  if ($('send').disabled) return;
  // without an endpoint built in, the mail program is the way
  if (!info.can_send) {
    mail();
    return;
  }
  busy = true;
  sync();
  $('send').classList.add('busy');
  $('send').textContent = t('Wird gesendet …');
  try {
    await invoke('send_bug_report', { report: report() });
    show('done');
  } catch (e) {
    $('fail-text').textContent = t('Grund: {0}. Du kannst den Bericht stattdessen per E-Mail schicken, er ist schon ausgefüllt.', t(Object.hasOwn(PROXY_REASONS, e) ? PROXY_REASONS[e] : String(e)).replace(/\.$/, ''));
    $('mail-addr').textContent = info.email;
    show('fail');
  } finally {
    busy = false;
    $('send').classList.remove('busy');
    $('send').textContent = info.can_send ? t('Senden') : t('Per E-Mail senden');
    sync();
  }
}
$('send').addEventListener('click', send);
$('retry').addEventListener('click', () => { show('form'); send(); });

(async () => {
  translatePage();
  setKind('bug');
  prefillErrors(window.BUG_ERRORS);
  info = await invoke('bug_info').catch(() => info);
  $('send').textContent = info.can_send ? t('Senden') : t('Per E-Mail senden');
  $('way').hidden = !info.can_send;
  paintPreview();
  sync();
  show('form');
  $('text').focus();
})();
