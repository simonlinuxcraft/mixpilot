const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};

const ICONS = {
  game: 'M6 11h4M8 9v4M15 12h.01M18 10h.01M7 6h10a5 5 0 0 1 4.9 6l-.7 3.6A3 3 0 0 1 16 17l-1.5-1.5h-5L8 17a3 3 0 0 1-5.2-1.4L2.1 12A5 5 0 0 1 7 6z',
  chat: 'M21 12a8 8 0 0 1-11.7 7.1L4 20l1-4.6A8 8 0 1 1 21 12z',
  media: 'M3 5h18v12H3zM8 21h8M10 8.5l5 3-5 3z',
  music: 'M9 18V5l12-2v13M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM21 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0z',
  aux: 'M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM7.8 7.8a6 6 0 0 0 0 8.4M16.2 7.8a6 6 0 0 1 0 8.4M5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14',
  master: 'M11 5 6 9H2v6h4l5 4V5zM15.5 8.5a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14',
};
const CHANNELS = [['game', 'Game'], ['chat', 'Chat'], ['media', 'Media'], ['music', t('Musik')], ['aux', 'Aux']];
// same curves as EQ_BUILTIN in core/src/config.rs
const EQ_BUILTIN = {
  flat: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
  bass: [6, 5, 3, 1, 0, 0, 0, 0, 0, 0],
  voice: [-3, -2, -1, 0, 2, 3, 3, 2, 0, -1],
  gaming: [3, 4, 2, 0, -1, 0, 1, 3, 2, 1],
  clear: [0, 0, -1, -1, 0, 1, 2, 3, 3, 2],
  music: [4, 4, 2, 0, -1, -1, 0, 1, 2, 2],
  film: [3, 2, 0, -1, -1, 1, 3, 2, 0, -1],
  laptop: [-6, -4, -1, 2, 2, 1, 0, 1, 1, 0],
};
const EQ_LABEL = { flat: 'Flat', bass: 'Bass', voice: t('Stimme'), gaming: 'Gaming', clear: t('Klar'), music: t('Musik'), film: t('Film'), laptop: t('Laptop') };
// more own presets would wrap the chips and push the sound tab into scrolling
const EQ_OWN_MAX = 4;
const isBuiltIn = (k) => Object.hasOwn(EQ_BUILTIN, k);
const presetLabel = (k) => (isBuiltIn(k) ? EQ_LABEL[k] : k);
const presetKeys = () => [...Object.keys(EQ_BUILTIN), ...Object.keys(cfg.eq_presets)];
const curveOf = (k) => (isBuiltIn(k) ? cfg.eq_edits[k] || EQ_BUILTIN[k] : cfg.eq_presets[k] || EQ_BUILTIN.flat);
// a channel whose own preset is gone plays flat, the core does the same
const chPreset = (id) => (isBuiltIn(cfg[id].eq) || cfg.eq_presets[cfg[id].eq] ? cfg[id].eq : 'flat');
// the built-in a name stands for: its key or a label in either language
const LABELS = { stimme: 'voice', klar: 'clear', musik: 'music', movie: 'film' };
const builtinFor = (n) => {
  const l = n.toLowerCase();
  return isBuiltIn(l) ? l : Object.hasOwn(LABELS, l) ? LABELS[l] : null;
};
const reservedName = (n) => builtinFor(n) !== null;
const curves = (o) => Object.fromEntries(Object.entries(o || {})
  .filter(([, g]) => Array.isArray(g) && g.length === 10 && g.every(Number.isFinite)));
const FREQ = ['31', '62', '125', '250', '500', '1k', '2k', '4k', '8k', '16k'];
const AUTOVOL = [
  ['off', t('Aus'), t('Kein Eingriff in die Lautstärke.')],
  ['soft', t('Sanft'), t('Gleicht Lautstärkesprünge zwischen Apps und Szenen behutsam aus.')],
  ['night', t('Nacht'), t('Leise Stellen lauter, Explosionen leiser. Für spät abends.')],
];
const NOISE = [['off', t('Aus')], ['normal', 'Normal'], ['strong', t('Stark')]];
const VOICE = [['natural', t('Natürlich')], ['warm', 'Warm'], ['radio', 'Radio'], ['podcast', t('Podcast')], ['laptop', t('Laptop-Mikro')]];
const VOICE_TEXT = {
  natural: t('Deine Stimme wie sie ist, nur Rumpeln unter 80 Hz wird entfernt.'),
  warm: t('Voller und weicher: mehr Körper, weniger Schärfe und Zischen.'),
  radio: t('Telefon- und Funkklang, nur das schmale Sprachband.'),
  podcast: t('Nah besprochene Podcast-Stimme: satt, klar und dicht.'),
  laptop: t('Für eingebaute Mikros in Laptop und Webcam: weniger Raumklang und Brummen, besser verständlich.'),
};
// autopilot events arrive from the core as key + arguments
const EVENTS = {
  easyeffects: 'Easy Effects läuft und zieht alle Apps zu sich, bitte schließen',
  sorted: '{0} in {1} einsortiert',
  moved: '{0} in {1} verschoben',
  direct: '{0} spielt wieder direkt',
  night_on: 'Nachtmodus an',
  night_off: 'Nachtmodus aus',
  output: 'Ausgabe: {0}',
  input: 'Mikrofon: {0}',
  mic_active: 'Mikrofon aktiv',
  mic_paused: 'Mikrofon pausiert, niemand nutzt es',
  mic_gone: 'Kein Mikrofon mehr da, das Mixpilot Mikrofon ist still',
  mic_lowered: 'Mikrofon übersteuert, Eingangspegel im System leiser gestellt',
  core_crashed: 'Der Audio-Kern ist abgestürzt und wurde neu gestartet. Ein Fehlerbericht hilft, die Ursache zu finden',
};

let cfg = null;
let tab = 'mixer';
// "Animationen" in the settings, or the system asks for less motion
const calm = () => (cfg && cfg.motion !== 'full') || matchMedia('(prefers-reduced-motion: reduce)').matches;
// device choices made in the setup dialog before the core has written a config
const pending = { output: '', input: '' };
const devCfg = () => cfg || pending;
// Master is the output device's own volume (the one GNOME and the volume keys change), not a Mixpilot stage
const masterDev = { volume: 0, mute: false, known: false };
const MIC_MUTED = 'Das Mikrofon ist stumm. Klick oben auf "stumm", um es wieder einzuschalten.';
const MASTER_FAILED = 'Lautstärke des Ausgabegeräts konnte nicht geändert werden';
let masterPending = null;
let masterBusy = false;
let masterTouched = 0;
// One volume command at a time, always with the newest value: parallel pactl calls can finish out of
// order and make the fader jump back and forth.
async function setMaster(v) {
  masterDev.volume = v;
  masterTouched = Date.now();
  masterPending = v;
  if (masterBusy) return;
  masterBusy = true;
  while (masterPending !== null) {
    const next = masterPending;
    masterPending = null;
    await invoke('set_master', { volume: next }).then(() => {
      masterDev.known = true;
      clearError(MASTER_FAILED);
    }, showError);
  }
  masterBusy = false;
  masterTouched = Date.now();
}
let masterPolling = false;
async function pollMaster() {
  // never read back while the user is moving the fader or right after: the device may not be there yet
  // and never start a second read while one waits for a slow pipewire-pulse
  if (document.hidden || masterBusy || masterPolling || Date.now() - masterTouched < 1200) return;
  masterPolling = true;
  const touched = masterTouched;
  try {
    const m = await invoke('get_master');
    // a fader move or mute click during the read is newer than what came back
    if (touched === masterTouched) Object.assign(masterDev, m, { known: true });
  } catch {
    masterDev.known = false;
  } finally {
    masterPolling = false;
  }
  paintAll();
}
let devices = { sinks: [], sources: [], default_sink: '', default_source: '' };
const painters = [];
const paintAll = () => painters.forEach((p) => p());

// what to try next, so a message never ends at "failed"
const HINTS = {
  'Audio-Kern nicht gefunden': 'Die Installation ist unvollständig. Installier Mixpilot neu.',
  'Audio-Kern gestoppt': 'Klick oben auf "Audio-Kern starten" und versuch es dann nochmal.',
  'Standard-Mikrofon konnte nicht gesetzt werden': 'Prüf, ob das Mikrofon noch angesteckt ist, und wähle es oben bei Eingabe neu aus.',
  'Aufnahme fehlgeschlagen': 'Prüf, ob ein Mikrofon angesteckt und oben bei Eingabe gewählt ist. In der Snap-Version muss außerdem der Mikrofon-Zugriff freigegeben sein, das zeigt die Einrichtung.',
  'Wiedergabe fehlgeschlagen': 'Prüf, ob oben bei Ausgabe dein Headset oder deine Lautsprecher gewählt sind.',
  'Lautstärke des Ausgabegeräts konnte nicht geändert werden': 'Das Gerät wurde vielleicht gerade getrennt. Wähle oben bei Ausgabe ein verbundenes Gerät.',
  'Der Audio-Kern startet nicht wieder.': 'Klick oben auf "Audio-Kern starten". Hilft das nicht, schick einen Bericht mit dem Protokoll des Audio-Kerns, es zeigt meist die Ursache.',
};
const HINT_RULES = [
  [/os error 28/, 'Der Speicherplatz ist voll. Mach etwas Platz frei, sonst werden Einstellungen nicht gespeichert.'],
  [/os error 13/, 'Mixpilot darf seine Einstellungen nicht speichern. Prüf, ob du in deinem Home-Verzeichnis schreiben darfst.'],
  [/^(pactl|pw-record|pw-play): .*(No such file|not found)/, 'Ein PipeWire-Werkzeug fehlt. Installier die PipeWire-Werkzeuge deiner Distribution (pactl, pw-record, pw-play).'],
  [/^(pactl|pw-record|pw-play): /, 'PipeWire antwortet nicht. Melde dich ab und wieder an oder starte den Rechner neu.'],
];
function errorHint(raw) {
  if (Object.hasOwn(HINTS, raw)) return HINTS[raw];
  if (Object.hasOwn(EN, raw)) return null;
  // unknown texts get the bug report pointer, add a rule once a message turns up often
  return HINT_RULES.find(([re]) => re.test(raw))?.[1] ?? 'Wenn das wieder passiert, schick bitte über "Fehler melden" einen Bericht.';
}

let errorShown = null;
let errorRank = 0;
const errorClosed = new Set();
// `again`: the rank of a message a poll repeats (higher wins); once closed it stays closed until its cause was gone.
// A poll only replaces a lower polled message, and a one-shot error only when the audio core is down (rank 3+).
function showError(e, again = 0) {
  const raw = String(e);
  const box = $('error');
  if (again && errorClosed.has(raw)) return;
  if (again && !box.hidden && errorShown !== raw && (errorRank ? errorRank > again : again < 3)) return;
  // a raw message from pactl or the system gets a translated frame and is marked as English
  const known = Object.hasOwn(EN, raw);
  // rewriting the same text would make screen readers repeat the alert
  if (box.hidden || errorShown !== raw) {
    const hadFocus = box.contains(document.activeElement);
    const part = el('span', null, raw);
    part.lang = 'en';
    const close = el('button', 'error-close', '×');
    close.type = 'button';
    close.setAttribute('aria-label', t('Meldung schließen'));
    close.addEventListener('click', () => {
      errorClosed.add(errorShown);
      clearError();
      document.querySelector('.tab[aria-selected="true"]')?.focus();
    });
    // first in the flow, so it floats to the top right corner
    const hint = errorHint(raw);
    const report = el('button', 'error-report', t('Fehler melden'));
    report.type = 'button';
    report.addEventListener('click', () => invoke('open_bug_report', { errors: raw }).catch(console.error));
    // no report button for messages that already say how the user fixes it
    box.replaceChildren(close, ...(known ? [t(raw)] : [`${t('Fehler:')} `, part]), ...(hint ? [el('span', 'error-hint', t(hint)), report] : []));
    if (hadFocus) close.focus();
  }
  errorShown = raw;
  errorRank = again;
  box.hidden = false;
}

// hides the banner, or with a message only while it still shows that one: once its cause is gone
// it must not stay up until some unrelated setting is saved
function clearError(raw) {
  if (raw !== undefined) errorClosed.delete(raw);
  if (raw !== undefined && errorShown !== raw) return;
  $('error').hidden = true;
  errorShown = null;
  errorRank = 0;
}

// A dialog takes the focus and makes the window behind it inert; closing gives the focus back.
function openDialog(o) {
  if (o.hidden) o.from = document.activeElement;
  o.hidden = false;
  document.querySelector('.app').inert = true;
  o.firstElementChild.focus();
}
// click on the backdrop or Escape closes the dialog
function dismissOn(o, close) {
  o.addEventListener('click', (e) => { if (e.target === o) close(); });
  o.addEventListener('keydown', (e) => { if (e.key === 'Escape') close(); });
}

function closeDialog(o) {
  o.hidden = true;
  document.querySelector('.app').inert = !!document.querySelector('.overlay:not([hidden])');
  o.from?.focus();
}

// Faders follow the core's cubic taper: gain = (v/100)^3
const fdb = (v) => (v <= 0 ? '-∞ dB' : `${(60 * Math.log10(v / 100)).toFixed(1)} dB`);

function defaults(c) {
  c.auto ??= true;
  for (const [id] of CHANNELS) {
    // as in the core: a missing channel starts with its own preset, a channel without one plays flat
    c[id] ??= { eq: { game: 'gaming', chat: 'voice', music: 'music' }[id] ?? 'flat' };
    c[id].volume ??= 100;
    c[id].mute ??= false;
    c[id].eq ??= 'flat';
  }
  c.chatmix = Number.isFinite(c.chatmix) ? Math.max(-100, Math.min(100, c.chatmix)) : 0;
  c.eq_on ??= true;
  c.preamp = Number.isFinite(c.preamp) ? Math.max(-12, Math.min(6, c.preamp)) : 0;
  c.motion ??= 'full';
  c.colors ??= 'classic';
  c.look ??= 'mixpilot';
  c.bass ??= 0;
  c.limiter ??= true;
  c.clarity ??= false;
  c.chat_denoise ??= false;
  c.auto_volume ??= 'off';
  // no prototype, as for the presets: a profile named "toString" is a plain key
  c.profiles = Object.assign(Object.create(null), c.profiles && typeof c.profiles === 'object' && !Array.isArray(c.profiles) ? c.profiles : {});
  if (!(c.profile in c.profiles)) c.profile = '';
  c.mic_devices = Object.assign(Object.create(null), c.mic_devices);
  c.device_profiles = Object.assign(Object.create(null), c.device_profiles && typeof c.device_profiles === 'object' && !Array.isArray(c.device_profiles) ? c.device_profiles : {});
  // no prototype: a preset named "__proto__" or "toString" is a plain key, never an inherited one
  c.eq_presets = Object.assign(Object.create(null), curves(c.eq_presets));
  c.eq_edits = Object.fromEntries(Object.entries(curves(c.eq_edits)).filter(([k]) => isBuiltIn(k)));
  // an own preset named like a later built-in ("Musik" before 0.0.6) becomes it; a different curve stays as its tuning
  for (const [name, g] of Object.entries(c.eq_presets)) {
    const k = builtinFor(name);
    if (!k) continue;
    if (!c.eq_edits[k] && g.some((v, i) => v !== EQ_BUILTIN[k][i])) c.eq_edits[k] = g;
    for (const [id] of CHANNELS) if (c[id].eq === name) c[id].eq = k;
    delete c.eq_presets[name];
  }
  // up to 0.0.2 one equalizer worked on everything; a tuned curve stays as an own preset
  if (Array.isArray(c.eq)) {
    const g = c.eq;
    const known = [...Object.values(EQ_BUILTIN), ...Object.values(c.eq_presets)].some((p) => p.every((v, i) => v === g[i]));
    if (!known && Object.keys(curves({ g })).length && Object.keys(c.eq_presets).length < EQ_OWN_MAX) c.eq_presets[t('Mein EQ')] ??= g.slice();
    delete c.eq;
  }
  c.output ??= '';
  c.input ??= '';
  c.mic ??= {};
  delete c.mic.gain;
  for (const m of [c.mic, ...Object.values(c.mic_devices || {})]) if (m.voice === 'broadcast') m.voice = 'podcast';
  Object.entries({ mute: false, noise: 'normal', agc: true, gate: true, voice: 'natural', monitor: false, deess: 'normal' })
    .forEach(([k, v]) => (c.mic[k] ??= v));
  c.ducking ??= true;
  c.duck_db ??= 12;
  c.night ??= {};
  c.night.enabled ??= false;
  c.night.from ??= 22;
  c.night.to ??= 7;
  c.auto_route ??= true;
  if (!Array.isArray(c.rules)) c.rules = [];
  return c;
}

// Save at most every 60 ms while dragging, always save the final value.
let lastSave = 0;
let saveTimer = null;
// set while an import or a reset replaces the file: nothing from this page may write over it
let frozen = false;
function save() {
  if (frozen) return;
  clearTimeout(saveTimer);
  const run = () => {
    lastSave = Date.now();
    const ack = cfg.config_reset === null;
    invoke('set_config', { cfg }).then(() => {
      // the null went out once; sending it again would delete a later note before it is shown
      if (ack && cfg.config_reset === null) delete cfg.config_reset;
      if (!errorRank) clearError();
    }, showError);
  };
  if (Date.now() - lastSave > 60) run();
  else saveTimer = setTimeout(run, 60);
}
const change = (fn) => () => { fn(); paintAll(); save(); };

// The tray menu writes "auto" and "mic.mute" into the same file. Take them over, otherwise the next
// save from this window would silently undo a mute made in the tray.
let refreshHotkey = async () => {};
async function pollConfig() {
  if (!cfg || document.hidden) return;
  // the desktop may answer late at login, and the key can change in the desktop's own settings
  if (tab === 'mic' || tab === 'settings') refreshHotkey();
  if (Date.now() - lastSave < 500) return;
  const c = await invoke('get_config').catch(() => null);
  if (!c || Date.now() - lastSave < 500) return;
  if (c.config_reset && c.config_reset !== cfg.config_reset) showReset(c.config_reset);
  const auto = c.auto ?? true;
  const mute = c.mic?.mute ?? false;
  // ChatMix can change through its keys
  const mix = c.chatmix ?? 0;
  if (auto !== cfg.auto || mute !== cfg.mic.mute || mix !== cfg.chatmix) {
    cfg.auto = auto;
    cfg.mic.mute = mute;
    cfg.chatmix = mix;
    paintAll();
  }
}

function bindSwitch(id, get, set) {
  const b = $(id);
  b.addEventListener('click', change(() => set(!get())));
  painters.push(() => b.setAttribute('aria-checked', String(!!get())));
}

function buttonGroup(container, options, get, set) {
  const box = $(container);
  const buttons = options.map(([value, label]) => {
    const b = el('button', null, label);
    b.addEventListener('click', change(() => set(value)));
    box.append(b);
    return [value, b];
  });
  painters.push(() => buttons.forEach(([v, b]) => b.setAttribute('aria-pressed', String(get() === v))));
}

// A value you can also type: click, type, Enter. Esc reverts, arrow keys step (Shift: 10 steps).
// German decimal commas and units ("75 %", "-6,5 dB") are accepted.
// min and max are in the stored unit, step in the typed one (toValue/fromValue convert); max may be a getter
function numField(input, { get, set, min, max, step = 1, show, toValue = (n) => n, fromValue = (v) => v, label }) {
  const clamp = (v) => Math.min(typeof max === 'function' ? max() : max, Math.max(min, v));
  input.classList.add('num');
  input.type = 'text';
  input.inputMode = 'decimal';
  input.spellcheck = false;
  input.setAttribute('aria-label', label);
  const commit = () => {
    // blur after Enter, Esc or Tab: an untouched field must not round the value or save
    if (input.value === show()) return;
    const n = parseFloat(input.value.replace(',', '.').replace(/[^0-9.+-]/g, ''));
    if (Number.isFinite(n)) {
      set(clamp(toValue(n)));
      paintAll();
      save();
    }
    input.value = show();
  };
  input.addEventListener('focus', () => input.select());
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') { commit(); input.blur(); }
    else if (e.key === 'Escape') { input.value = show(); input.blur(); }
    else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
      e.preventDefault();
      const d = (e.key === 'ArrowUp' ? 1 : -1) * step * (e.shiftKey ? 10 : 1);
      set(clamp(toValue(fromValue(get()) + d)));
      paintAll();
      save();
      input.value = show();
      input.select();
    }
  });
  input.addEventListener('blur', commit);
  painters.push(() => { if (document.activeElement !== input) input.value = show(); });
  return input;
}

// what a screen reader says for a slider, like the readout next to it; written only when it changes
function valueText(r, s) {
  if (r.getAttribute('aria-valuetext') !== s) r.setAttribute('aria-valuetext', s);
}

let sysLevel = null;
let micDev = null;
let levelSetAt = 0;
const mic = () => (micDev && cfg.mic_devices?.[micDev]) || cfg.mic;
function setMic(k, v) {
  if (micDev) {
    cfg.mic_devices[micDev] ??= Object.fromEntries(['noise', 'deess', 'voice', 'agc', 'gate'].map((x) => [x, cfg.mic[x]]));
    cfg.mic_devices[micDev][k] = v;
  } else if (k !== 'level') cfg.mic[k] = v;
  return v;
}

function bindRange(id, get, set, text) {
  const r = $(id);
  r.addEventListener('input', change(() => set(Number(r.value))));
  painters.push(() => {
    if (document.activeElement !== r) r.value = get();
    if (text) valueText(r, text());
  });
}

// Mouse wheel over a control changes it (up = more, Shift = 10 steps); the page itself never scrolls.
document.addEventListener('wheel', (e) => {
  const t = e.target.closest('input');
  // Ctrl+wheel zooms the page; Shift+wheel may come in as sideways scrolling, a sideways touchpad swipe alone changes nothing
  const d = e.deltaY || (e.shiftKey ? e.deltaX : 0);
  if (!t || t.disabled || e.ctrlKey || !d) return;
  if (t.type === 'range') {
    e.preventDefault();
    const step = Number(t.step || 1) * (e.shiftKey ? 10 : 1);
    const v = Number(t.value) + (d < 0 ? step : -step);
    t.value = String(Math.min(Number(t.max), Math.max(Number(t.min), v)));
    t.dispatchEvent(new Event('input', { bubbles: true }));
  } else if (t.classList.contains('num')) {
    e.preventDefault();
    t.dispatchEvent(new KeyboardEvent('keydown', { key: d < 0 ? 'ArrowUp' : 'ArrowDown', shiftKey: e.shiftKey }));
    t.blur();
  }
}, { passive: false });

// ---------- meters ----------
// peak (linear) -> fraction of the meter, -60 dB .. 0 dB
const frac = (v) => (v > 0 ? Math.max(0, Math.min(1, (20 * Math.log10(v) + 60) / 60)) : 0);
function makeSegments(parent, n) {
  const segs = [];
  for (let i = 0; i < n; i++) {
    const s = el('i');
    // scale is -60..0 dBFS: red from -3 dB, yellow from -12 dB
    const db = (i / n) * 60 - 60;
    s.dataset.zone = db >= -3 ? 'hi' : db >= -12 ? 'mid' : 'low';
    parent.append(s);
    segs.push(s);
  }
  let shown = 0;
  // the highest segment stays lit for a second, then falls one segment per tick
  let peak = 0;
  let held = 0;
  return (f) => {
    const lit = Math.round(f * n);
    // touch only the segments between the old and the new height
    for (let i = Math.min(lit, shown); i < Math.max(lit, shown); i++) segs[i].className = i < lit ? segs[i].dataset.zone : '';
    shown = lit;
    const p = cfg?.motion === 'off' ? 0 : lit >= peak ? lit : held > 0 ? peak : peak - 1;
    held = lit >= peak ? 20 : held - 1;
    if (p !== peak && peak > 0) segs[peak - 1].classList.remove('peak');
    peak = p;
    if (peak > lit) segs[peak - 1].classList.add('peak');
  };
}
// smooth fall like a real meter: rise instantly, fall about 30 dB per second (50 ms ticks)
function decay(prev, now) {
  return Math.max(now, prev - (cfg?.motion === 'off' ? 0.1 : 0.025));
}

// ---------- mixer ----------
const strips = {};
const MUTE_ICON = '<svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><path d="M11 5 6 9H2v6h4l5 4V5zM22 9l-6 6M16 9l6 6"></path></svg>';
const CHEVRON = '<svg width="10" height="6" viewBox="0 0 10 6" aria-hidden="true"><path d="M1 1l4 4 4-4"></path></svg>';
function strip(id, label, master) {
  const root = el('div', master ? 'strip master' : 'strip');
  const head = el('div', 'strip-head');
  head.innerHTML = `<svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true"><path d="${ICONS[id]}"></path></svg>`;
  const dot = el('span', 'dot');
  head.append(el('h2', 'strip-name', label), dot);
  const body = el('div', 'strip-body');
  const meter = el('div', 'meter');
  const cl = el('div', 'col');
  const cr = el('div', 'col');
  meter.append(cl, cr);
  const setL = makeSegments(cl, 52);
  const setR = makeSegments(cr, 52);
  const fwrap = el('div', 'fwrap');
  const fader = el('input', 'fader');
  Object.assign(fader, { type: 'range', min: 0, max: 100, step: 1 });
  fader.setAttribute('aria-label', t('{0} Lautstärke', label));
  fwrap.append(fader);
  body.append(meter, fwrap);
  if (!master) {
    const scale = el('div', 'scale');
    scale.setAttribute('aria-hidden', 'true');
    for (const db of [0, 6, 12, 24, 48]) scale.appendChild(el('span', null, String(db))).style.setProperty('--at', String(1 - Math.pow(10, -db / 60)));
    fwrap.before(scale);
  }
  const value = el('input', 'value');
  const apps = el('div', 'appchips');
  root.append(head, apps, body, value);

  const get = () => (master ? masterDev.volume : cfg[id].volume);
  // while the user moves it the fader leads; otherwise it follows changes from outside (volume keys,
  // the tray), also when it still has the focus from an earlier click
  let moved = 0;
  fader.addEventListener('input', () => (moved = Date.now()));
  if (master) {
    fader.addEventListener('pointerdown', () => (masterTouched = Date.now()));
    fader.addEventListener('input', () => { setMaster(Number(fader.value)); paintAll(); });
  } else {
    fader.addEventListener('input', change(() => (cfg[id].volume = Number(fader.value))));
  }
  const mute = el('button', 'mute');
  mute.innerHTML = MUTE_ICON;
  if (master) mute.append(t('Stumm'));
  mute.setAttribute('aria-label', t('{0} stumm', label));
  let chip = null;
  const btns = el('div', 'btns');
  if (master) {
    mute.addEventListener('click', async () => {
      masterDev.mute = !masterDev.mute;
      masterTouched = Date.now();
      paintAll();
      await invoke('set_master_mute', { mute: masterDev.mute }).catch(showError);
    });
    btns.append(mute);
    apps.append(el('span', null, t('Ausgabegerät')));
    apps.title = t('Systemlautstärke deines Ausgabegeräts');
    root.append(btns);
  } else {
    mute.addEventListener('click', change(() => (cfg[id].mute = !cfg[id].mute)));
    chip = el('button', 'eqchip');
    chip.setAttribute('aria-haspopup', 'menu');
    chip.setAttribute('aria-expanded', 'false');
    chip.addEventListener('click', (e) => {
      e.stopPropagation();
      if (eqMenu?.chip === chip) closeEqMenu();
      else openEqMenu(id, chip);
    });
    btns.append(mute, chip);
    root.append(btns);
  }
  painters.push(() => {
    // while it moves, range and value are the user's; above 100 % (the volume keys go up to 150) the
    // range is 150, so touching it does not cut the volume down
    if (Date.now() - moved > 800) {
      if (master) fader.max = masterDev.volume > 100 ? 150 : 100;
      fader.value = get();
    }
    const muted = master ? masterDev.mute : cfg[id].mute;
    const level = master ? (masterDev.known ? `${masterDev.volume} %` : t('kein Gerät')) : fdb(cfg[id].volume);
    valueText(fader, muted ? `${level}, ${t('stumm')}` : level);

    mute.setAttribute('aria-pressed', String(muted));
    if (chip) {
      const name = presetLabel(chPreset(id));
      chip.replaceChildren(el('span', null, name));
      chip.insertAdjacentHTML('beforeend', CHEVRON);
      chip.classList.toggle('lit', cfg.eq_on && curveOf(chPreset(id)).some((v) => v !== 0));
      chip.title = name;
      chip.setAttribute('aria-label', t('Klang {0}: {1}, wählen', label, name));
    }
  });
  if (master) {
    numField(value, {
      label: t('Master in Prozent'),
      get: () => masterDev.volume,
      set: (v) => setMaster(Math.round(v)),
      min: 0, max: () => Number(fader.max),
      show: () => (masterDev.mute ? t('stumm') : masterDev.known ? `${masterDev.volume} %` : t('kein Gerät')),
    });
  } else {
    // typed in dB like the readout; the fader position follows the core's cubic taper
    numField(value, {
      label: t('{0} in dB', label),
      get: () => cfg[id].volume,
      set: (v) => (cfg[id].volume = Math.round(v * 10) / 10),
      min: 0, max: 100,
      toValue: (db) => (db <= -60 ? 0 : 100 * Math.pow(10, Math.min(0, db) / 60)),
      fromValue: (v) => (v <= 0 ? -60 : 60 * Math.log10(v / 100)),
      show: () => (cfg[id].mute ? t('stumm') : fdb(cfg[id].volume)),
    });
  }
  strips[id] = { setL, setR, dot, apps, l: 0, r: 0, appsKey: '' };
  return root;
}

// The small window: faders, mute and ChatMix only, to keep open next to a game.
function buildCompact() {
  const box = $('compact');
  for (const [id, label] of [...CHANNELS, ['master', 'Master']]) {
    const master = id === 'master';
    const row = el('div', master ? 'c-row master' : 'c-row');
    row.style.setProperty('--ch', `var(--ch-${id})`);
    row.innerHTML = `<svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true"><path d="${ICONS[id]}"></path></svg>`;
    const r = el('input', 'hz');
    Object.assign(r, { type: 'range', min: 0, max: 100, step: 1 });
    r.setAttribute('aria-label', t('{0} Lautstärke', label));
    const val = el('span', 'mono');
    const mute = el('button', 'mute');
    mute.innerHTML = MUTE_ICON;
    mute.setAttribute('aria-label', t('{0} stumm', label));
    let moved = 0;
    r.addEventListener('input', () => (moved = Date.now()));
    if (master) {
      r.addEventListener('pointerdown', () => (masterTouched = Date.now()));
      r.addEventListener('input', () => { setMaster(Number(r.value)); paintAll(); });
      mute.addEventListener('click', async () => {
        masterDev.mute = !masterDev.mute;
        masterTouched = Date.now();
        paintAll();
        await invoke('set_master_mute', { mute: masterDev.mute }).catch(showError);
      });
    } else {
      r.addEventListener('input', change(() => (cfg[id].volume = Number(r.value))));
      mute.addEventListener('click', change(() => (cfg[id].mute = !cfg[id].mute)));
    }
    row.append(el('span', 'c-name', label), r, val, mute);
    box.append(row);
    painters.push(() => {
      const muted = master ? masterDev.mute : cfg[id].mute;
      if (Date.now() - moved > 800) {
        if (master) r.max = masterDev.volume > 100 ? 150 : 100;
        r.value = master ? masterDev.volume : cfg[id].volume;
      }
      const level = master ? (masterDev.known ? `${masterDev.volume} %` : t('kein Gerät')) : fdb(cfg[id].volume);
      val.textContent = muted ? t('stumm') : level;
      valueText(r, muted ? `${level}, ${t('stumm')}` : level);
      mute.setAttribute('aria-pressed', String(muted));
    });
  }
  const cm = el('div', 'c-row c-cm');
  const r = el('input', 'hz');
  Object.assign(r, { type: 'range', min: -100, max: 100, step: 5 });
  r.setAttribute('aria-label', t('ChatMix zwischen Game und Chat'));
  let moved = 0;
  r.addEventListener('input', change(() => { moved = Date.now(); cfg.chatmix = Number(r.value); }));
  const [game, chat] = [el('span', 'mono'), el('span', 'mono')];
  cm.append(el('span', 'c-name', 'ChatMix'), game, r, chat);
  box.append(cm);
  painters.push(() => {
    const c = Math.round(50 + cfg.chatmix / 2);
    if (Date.now() - moved > 800) r.value = cfg.chatmix;
    game.textContent = `Game ${100 - c}`;
    chat.textContent = `${c} Chat`;
    valueText(r, `Game ${100 - c} %, Chat ${c} %`);
  });
  $('win-compact').addEventListener('click', () => setCompact(false));
  $('to-compact').addEventListener('click', () => setCompact(true));
}
let wasMax = false;
async function setCompact(on) {
  eqLeave();
  const root = document.documentElement;
  if (on) root.dataset.compact = '';
  else delete root.dataset.compact;
  $('compact').hidden = !on;
  $(on ? 'win-compact' : 'to-compact').focus();
  const win = window.__TAURI__.window?.getCurrentWindow?.();
  const Size = window.__TAURI__.dpi?.LogicalSize;
  if (!win || !Size) return;
  try {
    if (on) wasMax = await win.isMaximized();
    await win.unmaximize();
    if (on) {
      await win.setMinSize(new Size(440, 400));
      await win.setSize(new Size(440, 400));
    } else {
      await win.setSize(new Size(1000, 720));
      await win.setMinSize(new Size(1000, 720));
      if (wasMax) await win.maximize();
    }
  } catch (e) {
    showError(e);
  }
}

function paintCardsMixer() {
  const c = cfg.chatmix;
  const chat = Math.round(50 + c / 2), game = 100 - chat;
  $('cm-game').textContent = `${game} %`;
  $('cm-chat').textContent = `${chat} %`;
  $('cm-game').classList.toggle('lean', c < 0);
  $('cm-chat').classList.toggle('lean', c > 0);
  const thumb = `(9px + ${(c + 100) / 200} * (100% - 18px))`;
  Object.assign($('cm-fill').style, c >= 0 ? { left: '50%', width: `calc(${thumb} - 50%)` } : { left: `calc${thumb}`, width: `calc(50% - ${thumb})` });
  $('chatmix').classList.toggle('detent', c % 25 === 0);
  valueText($('chatmix'), `Game ${game} %, Chat ${chat} %`);
}

// ---------- sound ----------
// Presets are edited here, the mixer picks one per channel. Built-ins can be tuned and reset,
// a new preset starts as a copy of the one on screen.
let selP = 'flat';
let editFor = null; // channel whose "Edit" opened the sound tab, gets a new preset right away
let naming = false;
let selBand = 2;
let paintSpectrum = () => {};

function setCurve(p, g) {
  if (isBuiltIn(p)) {
    if (g.every((x, j) => x === EQ_BUILTIN[p][j])) delete cfg.eq_edits[p];
    else cfg.eq_edits[p] = g.slice();
  } else if (cfg.eq_presets[p]) {
    cfg.eq_presets[p] = g.slice();
  }
}
const eqUndo = [];
const eqRedo = [];
const eqBase = {};
let eqStepAt = 0;
const eqBefore = (p) => (isBuiltIn(p) ? EQ_BUILTIN[p] : eqBase[p]);
function eqListen(before) {
  if (!before && cfg.eq_held) {
    setCurve(cfg.eq_held.p, cfg.eq_held.g);
    delete cfg.eq_held;
  } else if (before && !cfg.eq_held && eqBefore(selP)) {
    cfg.eq_held = { p: selP, g: curveOf(selP).slice() };
    setCurve(selP, eqBefore(selP));
  }
}
function eqLeave() {
  if (!cfg?.eq_held) return;
  eqListen(false);
  paintAll();
  save();
}
function eqStep(band) {
  eqListen(false);
  const last = eqUndo[eqUndo.length - 1];
  if (!(last && last.p === selP && last.band === band && Date.now() - eqStepAt < 800)) {
    eqUndo.push({ p: selP, band, g: curveOf(selP).slice() });
    if (eqUndo.length > 50) eqUndo.shift();
    eqBase[selP] ??= curveOf(selP).slice();
  }
  eqStepAt = Date.now();
  eqRedo.length = 0;
}
function eqBack(from, to) {
  eqListen(false);
  let s = from.pop();
  while (s && !isBuiltIn(s.p) && !cfg.eq_presets[s.p]) s = from.pop();
  if (!s) return;
  to.push({ p: s.p, band: -1, g: curveOf(s.p).slice() });
  setCurve(s.p, s.g);
  selP = s.p;
  eqStepAt = 0;
}

function setBand(i, v) {
  eqStep(i);
  if (isBuiltIn(selP)) {
    const g = curveOf(selP).slice();
    g[i] = v;
    if (g.every((x, j) => x === EQ_BUILTIN[selP][j])) delete cfg.eq_edits[selP];
    else cfg.eq_edits[selP] = g;
  } else if (cfg.eq_presets[selP]) {
    cfg.eq_presets[selP][i] = v;
  }
}

function nameField() {
  const input = el('input', 'chip-name');
  Object.assign(input, { type: 'text', maxLength: 20, spellcheck: false, placeholder: t('Name') });
  input.dataset.k = 'name';
  input.setAttribute('aria-label', t('Name für das neue Preset'));
  // stays in place while empty, so the alert is read out when the text arrives
  const msg = el('span', 'name-error');
  msg.id = 'name-error';
  msg.setAttribute('role', 'alert');
  const done = () => { naming = false; paintAll(); };
  const commit = () => {
    const n = input.value.trim();
    if (!naming) return;
    if (!n) return done();
    // a name already in use would silently replace that preset's curve
    const taken = reservedName(n) ? 'So heißt schon ein eingebautes Preset' : n !== selP && Object.hasOwn(cfg.eq_presets, n) ? 'So heißt schon eines deiner Presets' : null;
    if (taken) {
      input.setAttribute('aria-invalid', 'true');
      input.setAttribute('aria-describedby', msg.id);
      msg.textContent = t(taken);
      return;
    }
    eqListen(false);
    cfg.eq_presets[n] = curveOf(selP).slice();
    selP = n;
    if (editFor) cfg[editFor].eq = n;
    editFor = null;
    naming = false;
    paintAll();
    save();
  };
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') commit();
    else if (e.key === 'Escape') done();
  });
  input.addEventListener('input', () => {
    input.removeAttribute('aria-invalid');
    input.removeAttribute('aria-describedby');
    msg.textContent = '';
  });
  input.addEventListener('blur', () => { if (input.getAttribute('aria-invalid')) done(); else commit(); });
  return [input, msg];
}

function presetChips(box) {
  let key = null;
  return () => {
    const own = Object.keys(cfg.eq_presets);
    const edited = isBuiltIn(selP) && !!cfg.eq_edits[selP];
    const k = JSON.stringify([own, selP, edited, naming]);
    if (k === key) return;
    key = k;
    // the chips are rebuilt, so keyboard focus moves to the new chip with the same job
    const focused = box.contains(document.activeElement) ? document.activeElement.dataset.k : null;
    box.replaceChildren();
    const chip = (text, k, cls, onClick, label) => {
      const b = el('button', cls, text);
      b.dataset.k = k;
      if (label) b.setAttribute('aria-label', label);
      b.addEventListener('click', onClick);
      box.append(b);
      return b;
    };
    // one list instead of a chip per preset: own presets no longer wrap the row
    const sel = el('select', 'mini');
    sel.dataset.k = `p:${selP}`;
    sel.setAttribute('aria-label', t('Preset wählen'));
    for (const p of presetKeys()) sel.append(new Option(presetLabel(p), p));
    sel.value = selP;
    sel.addEventListener('change', () => { eqLeave(); selP = sel.value; naming = false; paintAll(); });
    box.append(sel);
    if (edited) {
      chip(t('Zurücksetzen'), 'reset', 'ghost', change(() => delete cfg.eq_edits[selP]), t('Preset {0} zurücksetzen', presetLabel(selP)));
    } else if (!isBuiltIn(selP)) {
      chip(t('Löschen'), 'delete', 'ghost', change(() => {
        eqListen(false);
        delete cfg.eq_presets[selP];
        delete eqBase[selP];
        for (const [id] of CHANNELS) if (cfg[id].eq === selP) cfg[id].eq = 'flat';
        selP = 'flat';
      }), t('Preset {0} löschen', selP));
    }
    if (naming) {
      const [input, msg] = nameField();
      box.append(input, msg);
      input.focus();
    } else {
      const full = own.length >= EQ_OWN_MAX;
      const b = chip(t('Speichern als …'), 'new', 'ghost', () => { if (!full) { naming = true; paintAll(); } }, t('Neues Preset als Kopie von {0}', presetLabel(selP)));
      if (full) {
        b.setAttribute('aria-disabled', 'true');
        b.title = t('Höchstens {0} eigene Presets, lösch zuerst eins', EQ_OWN_MAX);
        // hidden text still serves as the description for screen readers
        const why = el('span', null, b.title);
        why.id = 'new-full';
        why.hidden = true;
        b.setAttribute('aria-describedby', why.id);
        box.append(why);
      }
    }
    // after naming, the focus lands on the preset that is now selected
    const next = focused === 'name' ? `p:${selP}` : focused;
    // a button that is gone after reset or delete hands the focus to the selected preset
    if (next) (box.querySelector(`[data-k="${CSS.escape(next)}"]`) ?? box.querySelector(`[data-k="${CSS.escape(`p:${selP}`)}"]`))?.focus();
  };
}

// The EQ button of a mixer strip opens this list: every preset, plus the way into the sound tab.
let eqMenu = null;
function closeEqMenu(refocus) {
  if (!eqMenu) return;
  eqMenu.box.remove();
  eqMenu.chip.setAttribute('aria-expanded', 'false');
  if (refocus) eqMenu.chip.focus();
  eqMenu = null;
}

function openEqMenu(id, chip) {
  closeEqMenu();
  const box = el('div', 'eqmenu');
  box.setAttribute('role', 'menu');
  const item = (text, role, onClick) => {
    const b = el('button', null, text);
    b.setAttribute('role', role);
    b.addEventListener('click', () => { closeEqMenu(true); onClick(); });
    box.append(b);
    return b;
  };
  for (const p of presetKeys()) {
    item(presetLabel(p), 'menuitemradio', change(() => (cfg[id].eq = p))).setAttribute('aria-checked', String(p === chPreset(id)));
  }
  box.append(el('div', 'eqmenu-sep'));
  item(t('Bearbeiten…'), 'menuitem', () => {
    selP = chPreset(id);
    naming = false;
    const soundTab = document.querySelector('.tab[data-tab="sound"]');
    soundTab.click();
    editFor = id;
    paintAll();
    soundTab.focus();
  });
  box.addEventListener('keydown', (e) => {
    const items = [...box.querySelectorAll('button')];
    const i = items.indexOf(document.activeElement);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      items[(i + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length].focus();
    } else if (e.key === 'Escape' || e.key === 'Tab') {
      // Tab then moves on from the chip, not from the removed menu
      closeEqMenu(true);
    }
  });
  document.body.append(box);
  const r = chip.getBoundingClientRect();
  box.style.minWidth = `${Math.max(150, r.width)}px`;
  box.style.left = `${Math.max(8, Math.min(r.left, innerWidth - box.offsetWidth - 8))}px`;
  // opens upwards when the strip sits near the bottom edge
  if (r.bottom + 4 + box.offsetHeight > innerHeight) box.style.bottom = `${innerHeight - r.top + 4}px`;
  else box.style.top = `${r.bottom + 4}px`;
  chip.setAttribute('aria-expanded', 'true');
  eqMenu = { box, chip };
  box.querySelector('[aria-checked="true"]').focus();
}

// ---------- select lists ----------
// The list a <select> opens is drawn by the desktop, in the desktop's colours. The app shows its
// own instead; the select stays the control with its label, value and keyboard focus.
let selMenu = null;
function closeSelMenu(refocus) {
  if (!selMenu) return;
  selMenu.box.remove();
  if (refocus) selMenu.sel.focus();
  selMenu = null;
}

function openSelMenu(sel, keyboard) {
  closeSelMenu();
  closeEqMenu();
  const box = el('div', 'eqmenu selmenu');
  box.setAttribute('role', 'listbox');
  box.setAttribute('aria-label', sel.getAttribute('aria-label') ?? sel.labels?.[0]?.firstChild?.textContent?.trim() ?? '');
  for (const o of sel.options) {
    // a disabled row of dashes is a divider
    if (o.disabled && /^[─-]+$/.test(o.text)) {
      box.append(el('div', 'eqmenu-sep'));
      continue;
    }
    const b = el('button', null, o.text);
    b.setAttribute('role', 'option');
    b.setAttribute('aria-selected', String(o.selected));
    b.disabled = o.disabled;
    b.addEventListener('click', () => {
      // after the mouse the focus stays out of the way, after the keyboard it returns to the select
      closeSelMenu(keyboard);
      if (sel.value === o.value) return;
      sel.value = o.value;
      sel.dispatchEvent(new Event('change', { bubbles: true }));
    });
    box.append(b);
  }
  box.addEventListener('keydown', (e) => {
    const items = [...box.querySelectorAll('button:not(:disabled)')];
    const i = items.indexOf(document.activeElement);
    const to = { ArrowDown: (i + 1) % items.length, ArrowUp: (i + items.length - 1) % items.length, Home: 0, End: items.length - 1 }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      items[to].focus();
    } else if (e.key === 'Escape' || e.key === 'Tab') {
      e.stopPropagation();
      closeSelMenu(true);
    } else if (e.key.length === 1 && e.key !== ' ') {
      // a letter or digit jumps to the next entry that starts with it
      const k = e.key.toLowerCase();
      [...items.slice(i + 1), ...items.slice(0, i + 1)].find((b) => b.textContent.toLowerCase().startsWith(k))?.focus();
    }
  });
  document.body.append(box);
  const r = sel.getBoundingClientRect();
  box.style.minWidth = `${r.width}px`;
  const below = innerHeight - r.bottom - 12;
  const up = below < Math.min(box.offsetHeight, 200) && r.top > below;
  box.style.maxHeight = `${(up ? r.top : innerHeight - r.bottom) - 12}px`;
  box.style.left = `${Math.max(8, Math.min(r.left, innerWidth - box.offsetWidth - 8))}px`;
  if (up) box.style.bottom = `${innerHeight - r.top + 4}px`;
  else box.style.top = `${r.bottom + 4}px`;
  selMenu = { box, sel };
  const at = box.querySelector('[aria-selected="true"]') ?? box.querySelector('button:not(:disabled)');
  at?.focus({ preventScroll: true });
  at?.scrollIntoView({ block: 'nearest' });
}

document.addEventListener('mousedown', (e) => {
  const sel = e.target.closest?.('select');
  if (selMenu && !selMenu.box.contains(e.target)) {
    const again = selMenu.sel === sel;
    closeSelMenu();
    // a second click on the same select only closes its list
    if (again) return e.preventDefault();
  }
  if (sel && !sel.disabled) {
    e.preventDefault();
    openSelMenu(sel, false);
  }
}, true);
document.addEventListener('keydown', (e) => {
  if (e.target.tagName === 'SELECT' && [' ', 'Enter', 'ArrowDown', 'ArrowUp'].includes(e.key)) {
    e.preventDefault();
    openSelMenu(e.target, true);
  }
}, true);
for (const ev of ['blur', 'resize']) window.addEventListener(ev, () => closeSelMenu());

function buildSound() {
  bindSwitch('bass-on', () => cfg.bass > 0, (on) => {
    if (on) cfg.bass = cfg.bass_last || 50;
    else { cfg.bass_last = cfg.bass; cfg.bass = 0; }
  });
  bindRange('bass-range', () => cfg.bass, (v) => (cfg.bass = v), () => `${cfg.bass} %`);
  numField($('bass-value'), { label: t('Bass Boost in Prozent'), get: () => cfg.bass, set: (v) => (cfg.bass = Math.round(v)), min: 0, max: 100, show: () => `${cfg.bass} %` });
  painters.push(() => ($('fx-bass').title = cfg.bass ? t('+{0} dB unter 100 Hz, mit Schutz gegen Übersteuern.', (cfg.bass * 0.12).toFixed(1)) : t('Aus.')));
  buttonGroup('autovol', AUTOVOL, () => cfg.auto_volume, (v) => (cfg.auto_volume = v));
  painters.push(() => ($('fx-autovol').title = (AUTOVOL.find(([k]) => k === cfg.auto_volume) || AUTOVOL[0])[2]));
  bindSwitch('limiter', () => cfg.limiter, (v) => (cfg.limiter = v));
  bindSwitch('clarity', () => cfg.clarity, (v) => (cfg.clarity = v));
  bindSwitch('chat-denoise', () => cfg.chat_denoise, (v) => (cfg.chat_denoise = v));

  bindSwitch('eq-on', () => cfg.eq_on, (v) => (cfg.eq_on = v));
  const sgn = (v) => `${v > 0 ? '+' : ''}${v.toFixed(1)}`;
  const sdb = (v) => `${sgn(v)} dB`;
  bindRange('preamp-range', () => cfg.preamp, (v) => (cfg.preamp = v), () => sdb(cfg.preamp));
  numField($('preamp'), { label: t('Vorverstärkung in dB'), get: () => cfg.preamp, set: (v) => (cfg.preamp = Math.round(v * 2) / 2), min: -12, max: 6, step: 0.5, show: () => sdb(cfg.preamp) });
  const paintChips = presetChips($('eq-presets'));
  const bands = $('bands');
  const bandEls = FREQ.map((f, i) => {
    const box = el('div', 'band');
    const val = numField(el('input'), {
      label: `Band ${f} Hz in dB`,
      get: () => (cfg.eq_held?.p === selP ? cfg.eq_held.g : curveOf(selP))[i],
      set: (v) => setBand(i, Math.round(v * 2) / 2),
      min: -12, max: 12, step: 0.5,
      show: () => sgn(curveOf(selP)[i]),
    });
    val.addEventListener('focus', () => { eqLeave(); selBand = i; paintAll(); });
    const line = el('div', 'stepline');
    line.append(val);
    box.append(line, el('span', 'mono freq', `${f} Hz`));
    bands.append(box);
    return box;
  });
  const step = (d) => change(() => {
    eqListen(false);
    const v = Math.max(-12, Math.min(12, curveOf(selP)[selBand] + d));
    if (v !== curveOf(selP)[selBand]) setBand(selBand, v);
  });
  const stepBtn = (id, sign, d, label) => {
    const b = el('button', 'btn small', sign);
    b.id = id;
    b.setAttribute('aria-label', label);
    b.addEventListener('click', step(d));
    return b;
  };
  const dec = stepBtn('eq-dec', '−', -0.5, t('Gewähltes Band 0,5 dB leiser'));
  const inc = stepBtn('eq-inc', '+', 0.5, t('Gewähltes Band 0,5 dB lauter'));
  $('eq-reset').addEventListener('click', change(() => { eqStep(-1); delete cfg.eq_edits[selP]; }));
  $('eq-undo').addEventListener('click', change(() => eqBack(eqUndo, eqRedo)));
  $('eq-redo').addEventListener('click', change(() => eqBack(eqRedo, eqUndo)));
  $('eq-now').addEventListener('click', change(() => eqListen(false)));
  $('eq-before').addEventListener('click', change(() => eqListen(true)));
  addEventListener('pagehide', eqLeave);
  if (cfg.eq_held) {
    const g = cfg.eq_held.g;
    if (!(Array.isArray(g) && g.length === FREQ.length && g.every(Number.isFinite))) delete cfg.eq_held;
    eqListen(false);
    save();
  }
  const useChips = CHANNELS.map(([id, label]) => {
    const b = el('button', 'usechip');
    b.style.setProperty('--ch', `var(--ch-${id})`);
    b.append(el('i'), label);
    b.addEventListener('click', change(() => (cfg[id].eq = chPreset(id) === selP ? 'flat' : selP)));
    $('eq-use').append(b);
    return [id, label, b];
  });
  for (const v of [12, 9, 6, 3, 0, -3, -6, -9, -12]) $('eq-axis').appendChild(el('span', v ? null : 'zero', (v > 0 ? '+' : '') + v)).style.top = `${(120 - v * 9) / 2.4}%`;
  const paintChart = eqChart($('eq-chart'));
  paintSpectrum = paintChart.spectrum;
  painters.push(() => {
    if (!isBuiltIn(selP) && !cfg.eq_presets[selP]) selP = 'flat';
    if (cfg.eq_held && cfg.eq_held.p !== selP) eqListen(false);
    const before = eqBefore(selP);
    const differs = !!cfg.eq_held || (!!before && curveOf(selP).some((v, i) => v !== before[i]));
    $('eq-now').setAttribute('aria-pressed', String(!cfg.eq_held));
    $('eq-before').setAttribute('aria-pressed', String(!!cfg.eq_held));
    $('eq-now').disabled = $('eq-before').disabled = !differs;
    $('eq-undo').disabled = !eqUndo.length;
    $('eq-redo').disabled = !eqRedo.length;
    for (const [id, label, b] of useChips) {
      const on = chPreset(id) === selP;
      b.setAttribute('aria-pressed', String(on));
      b.disabled = on && selP === 'flat';
      b.title = on ? t('{0} benutzt dieses Preset. Klick stellt den Kanal auf Flat.', label) : t('{0} auf dieses Preset stellen', label);
    }
    const used = CHANNELS.filter(([id]) => chPreset(id) === selP).map(([, l]) => l);
    const edited = isBuiltIn(selP) && (cfg.eq_edits[selP] || cfg.eq_held);
    $('eq-name').textContent = edited ? t('(geändert)') : '';
    $('eq-reset').disabled = !edited;
    $('eq-presets').title = used.length ? t('Benutzt von {0}. Änderungen hörst du dort sofort.', used.join(', '))
      : t('Kein Kanal benutzt dieses Preset. Im Mixer wählst du es über den EQ-Knopf eines Kanals.');
    paintChips();
    const g = curveOf(selP);
    bandEls.forEach((box, i) => box.classList.toggle('sel', i === selBand));
    document.querySelector('.eqcard').classList.toggle('off', !cfg.eq_on);
    const line = bandEls[selBand].firstChild;
    if (dec.parentNode !== line) { line.prepend(dec); line.append(inc); }
    paintChart(g);
  });
}

// The curve through the ten bands with a handle on each. Drag a handle up or down, a click anywhere in
// a band's column takes that band. The picture is for the mouse; keys and screen readers use the fields below.
function eqChart(box) {
  const x = (i) => 35 + i * 70;
  const y = (v) => 120 - v * 9;
  const grid = [12, 9, 6, 3, 0, -3, -6, -9, -12].map((v) => `<path class="${v ? 'g' : 'g zero'}" d="M0 ${y(v)} H700"></path>`).join('')
    + FREQ.map((_, i) => `<path class="g v" d="M${x(i)} 0 V240"></path>`).join('');
  box.innerHTML = `<svg viewBox="0 0 700 240" preserveAspectRatio="none">${grid}<path class="spec"></path><path class="area"></path><path class="glow"></path><path class="line"></path></svg>`;
  const [area, glow, line] = ['area', 'glow', 'line'].map((c) => box.querySelector(`.${c}`));
  const dots = FREQ.map(() => box.appendChild(el('i', 'eq-dot')));
  const r1 = (n) => Math.round(n * 10) / 10;
  const draw = (g) => {
    // smooth through every band and flat out to both edges
    const q = [[0, y(g[0])], ...g.map((v, i) => [x(i), y(v)]), [700, y(g[9])]];
    const p = (i) => q[Math.max(0, Math.min(q.length - 1, i))];
    let d = `M0 ${r1(q[0][1])}`;
    for (let i = 0; i < q.length - 1; i++) {
      const [a, b, c, e] = [p(i - 1), p(i), p(i + 1), p(i + 2)];
      d += ` C${r1(b[0] + (c[0] - a[0]) / 6)} ${r1(b[1] + (c[1] - a[1]) / 6)} ${r1(c[0] - (e[0] - b[0]) / 6)} ${r1(c[1] - (e[1] - b[1]) / 6)} ${c[0]} ${r1(c[1])}`;
    }
    line.setAttribute('d', d);
    glow.setAttribute('d', d);
    area.setAttribute('d', `${d} V120 H0 Z`);
    dots.forEach((dot, i) => {
      dot.style.left = `${x(i) / 7}%`;
      dot.style.top = `${y(g[i]) / 2.4}%`;
      dot.classList.toggle('sel', i === selBand);
    });
  };
  // what is playing right now, behind the curve: 24 bands over the same frequency axis
  const spec = box.querySelector('.spec');
  let heights = [];
  const spectrum = (bands) => {
    if (!bands?.length) {
      if (heights.length) spec.setAttribute('d', '');
      heights = [];
      return;
    }
    heights = bands.map((v, i) => decay(heights[i] ?? 0, Math.max(0, Math.min(1, v))));
    const w = 630 / (heights.length - 1);
    // rounded through the midpoints between the bands
    const pt = heights.map((v, i) => [35 + i * w, 240 - v * 200]);
    const mid = pt.slice(1).map((p, i) => `Q${r1(pt[i][0])} ${r1(pt[i][1])} ${r1((pt[i][0] + p[0]) / 2)} ${r1((pt[i][1] + p[1]) / 2)}`).join(' ');
    spec.setAttribute('d', `M0 240 V${r1(pt[0][1])} ${mid} L700 ${r1(pt.at(-1)[1])} V240 Z`);
  };
  let drag = null;
  const at = (e) => {
    const r = box.getBoundingClientRect();
    const v = Math.max(-12, Math.min(12, Math.round((120 - (e.clientY - r.top) / r.height * 240) / 4.5) / 2));
    if (v === curveOf(selP)[drag]) return;
    setBand(drag, v);
    paintAll();
    save();
  };
  box.addEventListener('pointerdown', (e) => {
    if (e.button) return;
    const r = box.getBoundingClientRect();
    drag = selBand = Math.max(0, Math.min(9, Math.floor((e.clientX - r.left) / r.width * 10)));
    box.setPointerCapture(e.pointerId);
    at(e);
    paintAll();
  });
  box.addEventListener('pointermove', (e) => { if (drag !== null) at(e); });
  for (const ev of ['pointerup', 'pointercancel']) box.addEventListener(ev, () => (drag = null));
  // a new preset glides into place; while dragging the handle stays under the pointer
  let shown = null;
  let raf = 0;
  return Object.assign((g) => {
    cancelAnimationFrame(raf);
    if (drag !== null || !shown || calm() || shown.every((v, i) => Math.abs(v - g[i]) < 1.5)) {
      draw(shown = g.slice());
      return;
    }
    const from = shown.slice();
    const t0 = performance.now();
    const frame = (now) => {
      const k = Math.min(1, (now - t0) / 200);
      const e = 1 - (1 - k) * (1 - k);
      draw(shown = from.map((v, i) => v + (g[i] - v) * e));
      if (k < 1) raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);
  }, { spectrum });
}

// ---------- microphone ----------
// The level in words for screen readers, same zones as the colours: yellow from -12 dB, red from -3 dB.
function levelMeter(meter) {
  const set = makeSegments(meter, 46);
  let shown = '';
  return (f) => {
    set(f);
    const db = f * 60 - 60;
    const text = f <= 0 ? t('kein Signal') : db < -12 ? t('zu leise') : db < -3 ? t('gut') : t('zu laut');
    const now = String(Math.round(f * 10) * 10);
    if (text + now === shown) return;
    shown = text + now;
    meter.setAttribute('aria-valuenow', now);
    meter.setAttribute('aria-valuetext', text);
  };
}
let setMicMeter = () => {};
let setMicInMeter = () => {};
function buildMic() {
  setMicMeter = levelMeter($('mic-meter'));
  setMicInMeter = levelMeter($('mic-in-meter'));
  $('mic-in-meter').append(Object.assign(el('b', 'thr'), { hidden: true, title: t('Schwelle des Noise Gate') }));
  painters.push(() => ($('voice-text').textContent = VOICE_TEXT[mic().voice] || ''));
  buttonGroup('noise', NOISE, () => mic().noise, (v) => setMic('noise', v));
  buttonGroup('deess', NOISE, () => mic().deess, (v) => setMic('deess', v));
  const voice = $('voice');
  for (const [v, label] of VOICE) voice.add(new Option(label, v));
  voice.addEventListener('change', change(() => setMic('voice', voice.value)));
  painters.push(() => (voice.value = mic().voice));
  const level = () => sysLevel ?? mic().level ?? 100;
  const setLevel = (v) => {
    levelSetAt = Date.now();
    return setMic('level', (sysLevel = Math.round(v)));
  };
  bindRange('mic-gain', level, setLevel, () => `${level()} %`);
  $('mic-gain').disabled = $('gain-text').disabled = true;
  numField($('gain-text'), { label: t('Eingangspegel in Prozent'), get: level, set: setLevel, min: 0, max: 100, show: () => `${level()} %` });
  bindSwitch('agc', () => mic().agc, (v) => setMic('agc', v));
  bindSwitch('gate', () => mic().gate, (v) => setMic('gate', v));
  bindSwitch('monitor', () => cfg.mic.monitor, (v) => (cfg.mic.monitor = v));
  // The desktop owns the key: switching on asks for it once in the desktop's own dialog.
  const hkOn = $('hotkey-on');
  const hk = $('hotkey');
  let hkBusy = false;
  let hkLast = { available: false, on: false, trigger: '' };
  const showHotkey = (s) => {
    hkLast = s;
    hkOn.setAttribute('aria-checked', String(s.on));
    hkOn.disabled = !s.available || hkBusy;
    hk.disabled = hkBusy;
    hk.hidden = !s.on;
    hk.textContent = s.trigger || t('Nicht belegt');
    const mix = [s.chatmix_game, s.chatmix_chat];
    $('key-mute').textContent = s.on && s.trigger ? s.trigger : t('Nicht belegt');
    $('key-chatmix').textContent = s.on && mix.some(Boolean) ? mix.map((k) => k || '?').join(' / ') : t('Nicht belegt');
    $('key-mute').disabled = $('key-chatmix').disabled = !s.available || hkBusy;
    $('keys-hint').hidden = s.available && !hkBusy;
    $('key-mute').title = $('key-chatmix').title = s.available ? t('Die Tasten vergibst du im Dialog deines Desktops, alle drei zusammen.') : '';
    $('keys-hint').textContent = hkBusy ? t('Wähle die Taste im Dialog deines Desktops.')
      : s.available ? t('Die Tasten vergibst du im Dialog deines Desktops, alle drei zusammen.')
      : t('Dein Desktop bietet Apps keine globalen Tastenkürzel an. Belege dort eigene Tasten mit den Befehlen mixpilot --toggle-mute, --chatmix-game und --chatmix-chat.');
    const long = hkBusy ? t('Wähle die Taste im Dialog deines Desktops.')
      : !s.available ? t('Dein Desktop bietet Apps keine globalen Tastenkürzel an.')
      : s.on ? t('Einmal drücken stumm, nochmal drücken wieder an. Auch im Spiel.')
      : t('Eine Taste schaltet das Mikrofon stumm und wieder an, egal welches Fenster vorne ist.');
    $('hotkey-text').textContent = hkBusy || !s.available ? long : t('Taste schaltet stumm');
    $('hotkey-text').title = long;
  };
  refreshHotkey = () => invoke('hotkey_status').then((s) => {
    if (hkBusy) return;
    showHotkey(s);
    // bound while the window was closed: remember it for the next start
    if (s.on && !cfg.mic_hotkey) {
      cfg.mic_hotkey = true;
      save();
    }
  }).catch(() => showHotkey({ available: false, on: false, trigger: '' }));
  showHotkey({ available: false, on: false, trigger: '' });
  const hotkeyCall = async (cmd, args) => {
    if (hkBusy) return;
    hkBusy = true;
    showHotkey(hkLast);
    const s = await invoke(cmd, args).catch((e) => (showError(e), null));
    hkBusy = false;
    if (s) showHotkey(s);
    if (s && cfg.mic_hotkey !== s.on) {
      cfg.mic_hotkey = s.on;
      save();
    }
    refreshHotkey();
  };
  hkOn.addEventListener('click', () => hotkeyCall('set_hotkey', { on: hkOn.getAttribute('aria-checked') !== 'true' }));
  hk.addEventListener('click', () => hotkeyCall('change_hotkey'));
  for (const id of ['key-mute', 'key-chatmix']) {
    $(id).addEventListener('click', () => (hkOn.getAttribute('aria-checked') === 'true' ? hotkeyCall('change_hotkey') : hotkeyCall('set_hotkey', { on: true })));
  }
  refreshHotkey();
  $('mic-state').addEventListener('click', async () => {
    try {
      await invoke('unmute_mic');
    } catch (e) {
      // still muted on disk: showing "active" would be a lie
      return showError(e);
    }
    cfg.mic.mute = false;
    clearError(MIC_MUTED);
    paintAll();
  });
  const test = $('mic-test'), label = $('mic-test-label');
  test.addEventListener('click', async () => {
    // a muted microphone would record five seconds of silence
    if (cfg.mic.mute) return showError(MIC_MUTED);
    test.disabled = true;
    let left = 5;
    label.textContent = t('Aufnahme {0} s', left);
    const count = setInterval(() => (label.textContent = t('Aufnahme {0} s', (left = Math.max(1, left - 1)))), 1000);
    const recorded = await invoke('mic_test_record').then(() => true, (e) => (showError(e), false));
    clearInterval(count);
    if (recorded) {
      label.textContent = t('Wiedergabe');
      await invoke('mic_test_play').catch(showError);
    }
    label.textContent = t('Mikrofon testen');
    test.disabled = false;
  });
  $('make-default').addEventListener('click', async () => {
    // pin the real microphone first, otherwise "system default" would point Mixpilot at itself
    if (!cfg.input && devices.default_source && devices.default_source !== 'mixpilot_mic') {
      cfg.input = devices.default_source;
      save();
    }
    try {
      await invoke('set_default_source', { name: 'mixpilot_mic' });
      // WirePlumber applies it a moment later, the core's list catches up on the next refresh
      devices.default_source = 'mixpilot_mic';
      paintDevices();
    } catch (e) {
      showError(e);
    }
  });
}

function paintDefaultMic() {
  const isDefault = devices.default_source === 'mixpilot_mic';
  const cur = devices.sources.find((s) => s.name === devices.default_source);
  $('default-mic-text').title = isDefault ? t('Mixpilot Mikrofon ist dein Standard-Mikrofon. Apps bekommen automatisch die bearbeitete Stimme.') : '';
  $('default-mic-text').textContent = isDefault
    ? t('Standard-Mikrofon für alle Apps')
    : t('Apps nutzen gerade: {0}. Setze Mixpilot als Standard oder wähle in Discord und Co. "Mixpilot Mikrofon".', cur ? cur.description : devices.default_source || t('unbekannt'));
  $('make-default').hidden = isDefault;
  const micName = cfg.input || devices.default_source;
  const mic = micName !== 'mixpilot_mic' && devices.sources.find((s) => s.name === micName);
  $('mic-name').textContent = mic ? mic.description : '';
}

// ---------- devices ----------
function fillSelect(select, list, current, defaultName, allowDefault) {
  const def = list.find((d) => d.name === defaultName);
  select.replaceChildren();
  if (allowDefault) select.add(new Option(def ? t('System-Standard ({0})', def.description) : t('System-Standard'), ''));
  // without the default entry an empty choice would leave the picker blank
  else if (!current) select.add(Object.assign(new Option(t('Mikrofon wählen'), ''), { disabled: true }));
  for (const d of list) select.add(new Option(d.description, d.name));
  if (current && !list.some((d) => d.name === current)) select.add(new Option(t('{0} (nicht verbunden)', current), current));
  select.value = current;
}

function paintDevices() {
  const c = devCfg();
  document.querySelectorAll('.output-select').forEach((s) => {
    if (document.activeElement !== s) fillSelect(s, devices.sinks, c.output, devices.default_sink, true);
  });
  // "system default" is not offered while the system default is Mixpilot's own microphone
  const micIsDefault = devices.default_source === 'mixpilot_mic';
  document.querySelectorAll('.input-select').forEach((s) => {
    if (document.activeElement !== s) fillSelect(s, devices.sources, c.input, devices.default_source, !micIsDefault);
  });
  document.querySelectorAll('.field.inline select').forEach((s) => (s.title = `${s.closest('label').title}: ${s.selectedOptions[0]?.text ?? ''}`));
  if (cfg) paintDefaultMic();
  const loop = !c.output && devices.default_sink.startsWith('mixpilot_');
  const loopMsg = 'Dein System-Standard für die Ausgabe ist ein Mixpilot-Kanal. Wähle oben bei Ausgabe dein Headset oder deine Lautsprecher.';
  const dupMsg = 'Mixpilot läuft zweimal, zum Beispiel als Snap und als deb. Beende oder deinstalliere eine der beiden Versionen, sonst gibt es jeden Kanal doppelt.';
  if (loop) showError(loopMsg, 1);
  else clearError(loopMsg);
  if (devices.duplicate) showError(dupMsg, 2);
  else clearError(dupMsg);
}

async function refreshDevices() {
  try {
    devices = await invoke('list_devices');
    paintDevices();
    deviceProfile();
    paintDevProfiles();
  } catch (e) {
    showError(e);
  }
}

function bindDevices() {
  for (const key of ['output', 'input']) {
    for (const s of document.querySelectorAll(`.${key}-select`)) {
      s.addEventListener('focus', refreshDevices);
      s.addEventListener('change', () => { devCfg()[key] = s.value; if (cfg) save(); paintDevices(); deviceProfile(true); paintDevProfiles(); });
    }
  }
}

// ---------- profiles ----------
// A profile is a snapshot of the sound, not of the setup: devices, the microphone and the app
// assignments stay as they are when one is picked.
const PROFILE_MAX = 6;
const PROFILE_KEYS = ['chatmix', 'bass', 'auto_volume', 'clarity'];
const profileNow = () => ({
  ...Object.fromEntries(CHANNELS.map(([id]) => [id, { volume: cfg[id].volume, mute: cfg[id].mute, eq: cfg[id].eq }])),
  ...Object.fromEntries(PROFILE_KEYS.map((k) => [k, cfg[k]])),
});
// field by field: the settings file comes back with its keys in another order
const profileChanged = () => {
  const [now, p] = [profileNow(), cfg.profiles[cfg.profile]];
  if (!p) return false;
  return PROFILE_KEYS.some((k) => now[k] !== p[k]) || CHANNELS.some(([id]) => ['volume', 'mute', 'eq'].some((k) => now[id][k] !== p[id]?.[k]));
};

const realSinks = () => devices.sinks.filter((d) => !d.name.startsWith('mixpilot'));
const outputNow = () => (cfg && realSinks().some((d) => d.name === cfg.output) ? cfg.output : devices.default_sink);
let outputSeen = null;
let outputWait = null;
function deviceProfile(sure) {
  const out = outputNow();
  if (!initialized || !out || out.startsWith('mixpilot')) return;
  if (!sure && outputSeen !== null && out !== outputSeen && out !== outputWait) return void (outputWait = out);
  outputWait = null;
  const name = cfg.device_profiles[out];
  if (outputSeen !== null && out !== outputSeen && name in cfg.profiles && name !== cfg.profile) {
    applyProfile(name);
    paintAll();
    save();
  }
  outputSeen = out;
}
let devProfilesKey = '';
function paintDevProfiles() {
  const box = $('devprofs');
  if (!initialized || box.contains(document.activeElement)) return;
  const names = Object.keys(cfg.profiles);
  const sinks = realSinks();
  const key = JSON.stringify([sinks.map((d) => [d.name, d.description]), names, cfg.device_profiles, outputNow()]);
  if (key === devProfilesKey) return;
  devProfilesKey = key;
  box.replaceChildren();
  if (!names.length) box.append(el('p', 'hint', t('Lege oben ein Profil an, dann kannst du es hier einem Gerät zuordnen.')));
  else if (!sinks.length) box.append(el('p', 'hint', t('Kein Ausgabegerät gefunden.')));
  else for (const d of sinks) {
    const active = d.name === outputNow();
    const row = el('div', 'app-row');
    const info = el('div');
    info.append(el('div', 'title small', d.description));
    row.title = active ? t('gerade aktiv') : t('verbunden');
    const s = el('select');
    s.setAttribute('aria-label', t('Profil für {0}', d.description));
    s.add(new Option(t('Kein Profil'), ''));
    for (const n of names) s.add(new Option(n, n));
    s.value = cfg.device_profiles[d.name] in cfg.profiles ? cfg.device_profiles[d.name] : '';
    s.addEventListener('change', () => {
      if (s.value) cfg.device_profiles[d.name] = s.value;
      else delete cfg.device_profiles[d.name];
      save();
    });
    row.append(el('span', active ? 'dot on' : 'dot'), info, s);
    box.append(row);
  }
}

function applyProfile(name) {
  const p = Object(cfg.profiles[name]);
  const take = (to, from, keys) => { for (const k of keys) if (typeof Object(from)[k] === typeof to[k]) to[k] = from[k]; };
  for (const [id] of CHANNELS) take(cfg[id], p[id], ['volume', 'mute', 'eq']);
  take(cfg, p, PROFILE_KEYS);
  cfg.profile = name;
}

function buildProfiles() {
  const sel = $('profile');
  const input = $('profile-name');
  const naming = (on) => {
    sel.hidden = on;
    input.hidden = !on;
    input.value = '';
    input.removeAttribute('aria-invalid');
    input.title = '';
    if (!on) sel.value = cfg.profile ? 'p:' + cfg.profile : '';
    (on ? input : sel).focus();
  };
  sel.addEventListener('change', () => {
    const v = sel.value;
    if (v === '!new') return naming(true);
    if (v === '!update') cfg.profiles[cfg.profile] = profileNow();
    else if (v === '!delete') {
      for (const k of Object.keys(cfg.device_profiles)) if (cfg.device_profiles[k] === cfg.profile) delete cfg.device_profiles[k];
      delete cfg.profiles[cfg.profile];
      cfg.profile = '';
    }
    else if (v.startsWith('p:')) applyProfile(v.slice(2));
    paintAll();
    save();
  });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') return naming(false);
    if (e.key !== 'Enter') return;
    const n = input.value.trim();
    if (!n) return naming(false);
    // a name already in use would silently replace that profile
    if (n in cfg.profiles) {
      input.setAttribute('aria-invalid', 'true');
      input.title = t('So heißt schon eines deiner Profile');
      return;
    }
    cfg.profiles[n] = profileNow();
    cfg.profile = n;
    naming(false);
    paintAll();
    save();
  });
  input.addEventListener('input', () => input.removeAttribute('aria-invalid'));
  input.addEventListener('blur', () => input.hidden || naming(false));
  let shown = '';
  painters.push(() => {
    const names = Object.keys(cfg.profiles);
    const changed = profileChanged();
    // rebuilt only when something in it changed, never under an open list
    const sig = JSON.stringify([names, cfg.profile, changed]);
    if (sig === shown) return;
    shown = sig;
    sel.replaceChildren();
    if (!cfg.profile) sel.add(new Option(t('Keins'), ''));
    for (const n of names) sel.add(new Option(n === cfg.profile && changed ? t('{0} (geändert)', n) : n, 'p:' + n));
    sel.add(Object.assign(new Option('──────', '-'), { disabled: true }));
    if (changed) sel.add(new Option(t('Änderungen speichern'), '!update'));
    const full = names.length >= PROFILE_MAX;
    sel.add(Object.assign(new Option(full ? t('Höchstens {0} Profile, lösch zuerst eins', PROFILE_MAX) : t('Speichern als …'), '!new'), { disabled: full }));
    if (cfg.profile) sel.add(new Option(t('„{0}“ löschen', cfg.profile), '!delete'));
    sel.value = cfg.profile ? 'p:' + cfg.profile : '';
  });
}

// ---------- automation ----------
function buildAuto() {
  bindSwitch('auto', () => cfg.auto, (v) => {
    cfg.auto = v;
    invoke('set_auto', { on: v }).catch(showError);
  });
  painters.push(() => {
    $('led').className = cfg.auto ? 'led on' : 'led';
    $('auto-note').textContent = cfg.auto
      ? t('Deine eigenen Einstellungen haben immer Vorrang.')
      : t('Der Autopilot ist aus: Zuordnung, Ducking und Nachtmodus ruhen.');
    for (const id of ['ducking', 'auto-route', 'night']) $(id).closest('.rule').classList.toggle('inactive', !cfg.auto);
  });
  bindSwitch('ducking', () => cfg.ducking, (v) => (cfg.ducking = v));
  // the same settings as on their own tabs, here so every automation is in one place
  bindSwitch('auto-limiter', () => cfg.limiter, (v) => (cfg.limiter = v));
  bindSwitch('auto-agc', () => mic().agc, (v) => setMic('agc', v));
  painters.push(() => {
    $('guard-state').textContent = mic().agc ? t('aktiv') : t('aus');
    $('guard-state').title = mic().agc ? '' : t('aus, braucht die Pegelautomatik');
    $('guard-state').classList.toggle('off', !mic().agc);
  });
  const av = $('auto-autovol');
  for (const [v, label] of AUTOVOL) av.add(new Option(label, v));
  av.addEventListener('change', change(() => (cfg.auto_volume = av.value)));
  painters.push(() => {
    av.value = cfg.auto_volume;
    const on = [cfg.ducking, cfg.auto_volume !== 'off', cfg.limiter, cfg.night.enabled, mic().agc, cfg.auto_route].filter(Boolean).length + 1;
    $('auto-count').textContent = t('{0} von 7 aktiv', on);
  });
  for (const b of document.querySelectorAll('.pagelink')) b.addEventListener('click', () => $(`tabbtn-${b.dataset.go}`).click());
  const duck = $('duck-db');
  for (const db of [6, 9, 12, 18, 24]) duck.add(new Option(`${db} dB`, String(db)));
  duck.addEventListener('change', change(() => (cfg.duck_db = Number(duck.value))));
  painters.push(() => (duck.value = String(cfg.duck_db)));
  bindSwitch('auto-route', () => cfg.auto_route, (v) => (cfg.auto_route = v));
  buttonGroup('event-filter', [['all', t('Alle')], ['mic', t('Mikrofon')], ['app', 'Apps']], () => eventFilter, (v) => (eventFilter = v));
  painters.push(() => paintEvents(allEvents));
  bindSwitch('night', () => cfg.night.enabled, (v) => (cfg.night.enabled = v));
  for (const [id, key] of [['night-from', 'from'], ['night-to', 'to']]) {
    const s = $(id);
    for (let h = 0; h < 24; h++) s.add(new Option(`${String(h).padStart(2, '0')} ${key === 'to' ? t('Uhr') : ''}`.trim(), String(h)));
    s.addEventListener('change', change(() => (cfg.night[key] = Number(s.value))));
    const other = key === 'from' ? 'to' : 'from';
    painters.push(() => {
      s.value = String(cfg.night[key]);
      // the same hour on both sides is an empty window, night mode would never start
      for (const o of s.options) o.disabled = Number(o.value) === cfg.night[other];
    });
  }
  const auto = $('autostart');
  const paintAutostart = () => invoke('get_autostart').then((on) => auto.setAttribute('aria-checked', String(on)), showError);
  auto.addEventListener('click', async () => {
    const on = auto.getAttribute('aria-checked') !== 'true';
    await invoke('set_autostart', { on }).catch(showError);
    paintAutostart();
  });
  paintAutostart();
}

function assign(key, channel) {
  forget(key);
  cfg.rules.unshift({ match: key, channel, user: true });
  save();
}
function forget(key) {
  cfg.rules = cfg.rules.filter((r) => !(r.user && r.match === key));
}

// Playing apps plus saved assignments of apps that are not playing, so a wrong choice can always be undone.
let apps = [];
let appsKey = '';
function paintApps(force) {
  const box = $('apps');
  if (!force && box.contains(document.activeElement)) return;
  const focusKey = box.contains(document.activeElement) ? document.activeElement.dataset.key : null;
  const saved = cfg.rules.filter((r) => r.user);
  const key = JSON.stringify([apps, saved]);
  if (key === appsKey) return;
  appsKey = key;
  const rows = apps.map((a) => ({ ...a, playing: true }));
  for (const r of saved) {
    if (!rows.some((a) => a.key === r.match)) rows.push({ name: r.match, key: r.match, channel: r.channel, playing: false });
  }
  box.replaceChildren();
  if (!rows.length) box.append(el('p', 'hint', t('Gerade spielt keine App Ton ab.')));
  for (const a of rows) {
    const own = saved.some((r) => r.match === a.key);
    const row = el('div', a.playing ? 'app-row' : 'app-row saved');
    const info = el('div');
    info.append(el('div', 'title small', a.name), el('p', 'hint', a.playing ? (own ? t('spielt gerade') : `${t('spielt gerade')}, ${t('automatisch')}`) : t('gemerkt, spielt gerade nicht')));
    const s = el('select');
    s.setAttribute('aria-label', t('Kanal für {0}', a.name));
    for (const [id, label] of CHANNELS) s.add(new Option(label, id));
    s.add(new Option(t('Nicht einsortieren'), 'none'));
    s.value = CHANNELS.some(([id]) => id === a.channel) ? a.channel : 'none';
    s.dataset.key = a.key;
    s.addEventListener('change', () => { assign(a.key, s.value); paintApps(true); });
    const x = el('button', 'forget', '×');
    x.title = t('Zuordnung vergessen');
    x.setAttribute('aria-label', t('Zuordnung für {0} vergessen', a.name));
    // keeps its space so all channel pickers line up
    x.style.visibility = own ? '' : 'hidden';
    // after forgetting, the focus moves to this app's channel picker if the app is still listed
    x.dataset.key = a.key;
    x.addEventListener('click', () => { forget(a.key); save(); paintApps(true); });
    row.append(el('span', a.playing ? 'dot on' : 'dot'), info, x, s);
    box.append(row);
  }
  if (focusKey) [...box.querySelectorAll('select')].find((e) => e.dataset.key === focusKey)?.focus();
}

// device events carry the node name; show what the device pickers show
function eventText(e) {
  const args = [...(e.args || [])];
  if (e.key === 'output' || e.key === 'input') {
    const d = [...devices.sinks, ...devices.sources].find((x) => x.name === args[0]);
    args[0] = !args[0] ? t('System-Standard') : d ? d.description : args[0];
  }
  // the core names channels in English, Music is the one with a German name
  if (e.key === 'sorted' || e.key === 'moved') args[1] = CHANNELS.find(([id]) => id === String(args[1]).toLowerCase())?.[1] ?? args[1];
  return t(EVENTS[e.key] || e.key || '', ...args);
}

let eventsKey = '';
// The line under the mixer: the last thing Autopilot did, or the ducking while it is at work.
let lastEvent = ['', ''];
let shownLast = '';
function paintLast(duckDb) {
  const ducked = duckDb <= -1;
  const [time, text] = ducked ? [t('jetzt'), t('Ducking: Game, Media und Musik {0} dB leiser', Math.round(-duckDb))] : lastEvent;
  if (text === shownLast) return;
  shownLast = text;
  $('last-time').textContent = time;
  $('last-event').textContent = text;
  $('to-history').setAttribute('aria-label', `${t('Verlauf')}: ${time} ${text}`);
  document.querySelector('.lastline').classList.toggle('live', ducked);
  for (const id of ['game', 'media', 'music']) strips[id]?.dot.closest('.strip').classList.toggle('ducked', ducked);
}
const eventKind = (k) => (k.startsWith('mic_') || k === 'input' ? 'mic' : ['sorted', 'moved', 'direct', 'easyeffects'].includes(k) ? 'app' : 'dev');
let eventFilter = 'all';
let allEvents = [];
function paintEvents(events) {
  allEvents = events;
  const key = JSON.stringify([events, eventFilter, apps.map((a) => [a.key, a.channel]), cfg.rules]);
  if (key === eventsKey) return;
  eventsKey = key;
  const ul = $('events');
  ul.replaceChildren();
  const last = events[events.length - 1];
  lastEvent = last ? [last.time, eventText(last)] : ['', t('Noch nichts passiert.')];
  shownLast = '';
  const shown = events.filter((e) => eventFilter === 'all' || eventKind(e.key) === eventFilter);
  if (!shown.length) ul.append(el('li', 'hint', t('Noch nichts passiert.')));
  for (const e of shown.slice(-30).reverse()) {
    const li = el('li');
    li.append(el('span', 'mono', e.time), el('i', `ev k-${eventKind(e.key)}`), el('span', 'ev-t', eventText(e)));
    const a = e.key === 'sorted' ? apps.find((x) => x.name === e.args?.[0]) : null;
    if (a && CHANNELS.some(([id]) => id === a.channel) && !cfg.rules.some((r) => r.user && r.match === a.key)) {
      const undo = el('button', 'linkbtn', t('Rückgängig'));
      undo.title = t('{0} nicht mehr einsortieren', a.name);
      undo.addEventListener('click', () => { assign(a.key, 'none'); paintApps(true); paintEvents(allEvents); });
      li.append(undo);
    }
    ul.append(li);
  }
}

// ---------- live state ----------
let shownChain = '';
function paintChain(s, lv) {
  const live = !!s.mic_active && !cfg.mic.mute;
  const m = mic();
  const db = (v) => `${v < 0 ? '\u2212' : v > 0 ? '+' : ''}${Math.abs(Math.round(v))} dB`;
  const off = t('aus');
  const agc = Math.round(lv.mic_agc_db ?? 0), nr = Math.round(lv.mic_nr_db ?? 0), de = Math.round(lv.mic_deess_db ?? 0);
  const open = (lv.mic_gate ?? 0) > 0.5;
  const thr = live && m.gate && m.noise === 'off' && lv.mic_gate_thr > 0 ? Math.round(frac(lv.mic_gate_thr) * 100) : 0;
  const rows = [
    ['st-agc', live && m.agc, db(agc), Math.abs(agc) / 30],
    ['st-nr', live && m.noise !== 'off', db(nr), -nr / 30],
    ['st-gate', live && m.gate, open ? t('offen') : t('zu'), open ? 1 : 0],
    ['st-deess', live && m.deess !== 'off', db(de), -de / 18],
  ];
  const key = JSON.stringify([rows, thr, live]);
  if (key === shownChain) return;
  shownChain = key;
  for (const [id, on, text, f] of rows) {
    const box = $(id);
    box.classList.toggle('idle', !on);
    box.lastElementChild.textContent = on ? text : live ? off : '';
    const bar = box.querySelector('.st-bar i');
    if (bar) bar.style.width = `${on ? Math.max(0, Math.min(1, f)) * 100 : 0}%`;
    else box.querySelector('.st-led').classList.toggle('on', !!on && f > 0);
  }
  const mark = $('mic-in-meter').querySelector('.thr');
  mark.hidden = !thr;
  mark.style.left = `calc(6px + (100% - 12px) * ${thr / 100})`;
}
let shownLimit = null;
function paintLimiter(db) {
  if (db === shownLimit) return;
  shownLimit = db;
  $('limiter-gr').firstElementChild.style.width = `${Math.min(100, -db * 100 / 12)}%`;
  $('limiter-db').textContent = `${db < 0 ? '\u2212' : ''}${-db} dB`;
}
let micLevel = 0;
let micInLevel = 0;
let clippedAt = 0;
let soundAt = Date.now();
let shownHint = '';
let shownDiag = '';
function paintDiag(s, lv) {
  const d = s.mic_diag || {};
  const db = (v, unit, sign) => (Number.isFinite(v) ? `${sign && v > 0 ? '+' : ''}${Math.round(v)} ${unit}` : '?');
  const tiles = !s.mic_active ? [] : [
    [t('Spitzenpegel'), lv.mic_raw > 0 ? db(20 * Math.log10(lv.mic_raw), 'dBFS') : '?'],
    [t('Grundrauschen'), db(d.hiss, 'dBFS')],
    [t('Übersteuerung (3 s)'), String(d.clips ?? 0)],
    [t('Abgesenkt um'), t('{0} Schritte', d.steps ?? 0)],
  ];
  const key = JSON.stringify(tiles) + s.mic_active + (s.mic_device || '') + !!s.no_core;
  if (key === shownDiag) return;
  shownDiag = key;
  const box = $('diag-text');
  box.title = tiles.length ? t('Gerät: {0}', s.mic_device || '?') : '';
  if (!tiles.length) {
    box.replaceChildren(el('p', 'hint', s.no_core ? t('Der Audio-Kern läuft nicht.') : t('Das Mikrofon ist gerade aus.')));
    return;
  }
  box.replaceChildren(...tiles.map(([label, value, tip]) => {
    const tile = el('div', 'tile');
    tile.title = tip || '';
    tile.append(el('span', 'lbl', label), el('b', 'mono', value));
    return tile;
  }));
}
function paintGainHint(hint) {
  // with Mixpilot as the system default the core records some other source, name unknown here
  const dev = devices.sources.find((d) => d.name === (cfg.input || devices.default_source) && !d.name.startsWith('mixpilot'));
  const key = hint + (dev ? dev.name : '') + mic().agc;
  if (key === shownHint) return;
  shownHint = key;
  $('gain-hint').classList.toggle('alert', hint !== '');
  $('gain-hint').textContent = hint === 'clip'
    ? mic().agc
      ? t('Dein Mikrofon übersteuert, bevor Mixpilot den Ton bekommt. Der Auto-Pegel stellt den Eingangspegel leiser.')
      : t('Dein Mikrofon übersteuert, bevor Mixpilot den Ton bekommt. Zieh den Eingangspegel weiter nach links.')
    : hint === 'silent'
      ? t('Von {0} kommt kein Ton. Sprich etwas, oder wähle oben bei Eingabe ein anderes Mikrofon.', dev ? dev.description : t('diesem Mikrofon'))
      : mic().agc ? t('Die Pegelautomatik hält dich gleichmäßig laut.')
      : t('Beim Sprechen sollte "Eingang" fast bis ans rechte Ende reichen, aber nicht ganz.');
}
// get_state runs on the main thread; when that stalls, the 50 ms interval must not pile up calls
let ticking = false;
let ticks = 0;
async function tick() {
  // "Animationen: Aus" shows the meters five times a second instead of twenty
  if (ticking || (cfg?.motion === 'off' && ++ticks % 4)) return;
  ticking = true;
  try {
    await tickOnce();
  } finally {
    ticking = false;
  }
}
async function tickOnce() {
  if (document.hidden) {
    // the silence count restarts when the window comes back
    soundAt = Date.now();
    return;
  }
  let s;
  try {
    s = await invoke('get_state', { micTest: tab === 'mic', spectrum: tab === 'sound' && !calm() });
  } catch {
    // no core: meters fall to zero and the microphone shows off instead of freezing on the last frame
    clippedAt = 0;
    s = { mic_active: false, no_core: true };
  }
  const lv = s.levels || {};
  if (s.mic_device && s.mic_device !== micDev) {
    micDev = s.mic_device;
    $('mic-gain').disabled = $('gain-text').disabled = false;
    sysLevel = null;
    paintAll();
  }
  if (s.mic_level != null && s.mic_level !== sysLevel && Date.now() - levelSetAt > 1500) {
    sysLevel = s.mic_level;
    $('mic-gain').value = sysLevel;
    const own = cfg.mic_devices?.[micDev];
    if (own && own.level != null && own.level !== sysLevel) {
      own.level = sysLevel;
      save();
    }
    paintAll();
  }
  for (const [id, st] of Object.entries(strips)) {
    const [l, r] = lv[id] || [0, 0];
    st.l = decay(st.l, frac(l));
    st.r = decay(st.r, frac(r));
    st.setL(st.l);
    st.setR(st.r);
    st.dot.className = st.l > 0.05 ? 'dot on' : 'dot';
    if (id !== 'master') {
      const names = (s.apps || []).filter((a) => a.channel === id).map((a) => a.name);
      const key = names.join('\n');
      if (key !== st.appsKey) {
        st.appsKey = key;
        st.apps.replaceChildren(...names.map((n) => el('span', null, n)));
      }
    }
  }
  // full scale from the device: clipped in its own preamp, no processing can undo that
  if (lv.mic_raw >= 0.99) clippedAt = Date.now();
  // an empty jack or a wrong default source gives digital silence or hiss far below -70 dBFS,
  // a real microphone in a quiet room does not; only a hint, the device is never switched
  if (!(lv.mic_raw >= 0 && lv.mic_raw <= 0.0003) || cfg.mic.mute) soundAt = Date.now();
  paintGainHint(Date.now() - clippedAt < 5000 ? 'clip' : Date.now() - soundAt > 10000 ? 'silent' : '');
  paintDiag(s, lv);
  if (tab === 'mic') paintChain(s, lv);
  micLevel = lv.mic >= 0 ? decay(micLevel, frac(lv.mic)) : 0;
  micInLevel = lv.mic_in >= 0 ? decay(micInLevel, frac(lv.mic_in)) : 0;
  setMicMeter(micLevel);
  setMicInMeter(micInLevel);
  $('mic-state').textContent = cfg.mic.mute ? t('stumm') : !s.mic_active ? ((s.devices?.sources ?? devices.sources).length ? t('Mikrofon aus') : t('kein Mikrofon')) : t('aktiv');
  $('mic-state').disabled = !cfg.mic.mute;
  $('mic-state').classList.toggle('off', !cfg.mic.mute && !s.mic_active);
  if (s.events) paintEvents(s.events);
  paintLast(lv.duck_db ?? 0);
  if (tab === 'sound') paintLimiter(cfg.limiter ? Math.min(0, Math.round(lv.limiter_db ?? 0)) : 0);
  paintSpectrum(tab === 'sound' && !calm() ? lv.spectrum : null);
  apps = s.apps || [];
  paintApps();
}

const CORE_CRASHED = 'Der Audio-Kern ist ausgefallen. Mixpilot startet ihn gleich neu, bis dahin spielen Apps direkt über dein Gerät.';
const CORE_DOWN = 'Der Audio-Kern startet nicht wieder.';
let coreWasOn = false;
let coreOffSince = 0;
async function pollCore() {
  const on = await invoke('core_status').catch(() => false);
  // only after it ran once: before that the setup check explains why it does not start
  if (on) {
    coreWasOn = true;
    coreOffSince = 0;
    clearError(CORE_CRASHED);
    clearError(CORE_DOWN);
  } else if (coreWasOn) {
    coreOffSince ||= Date.now();
    if (Date.now() - coreOffSince > 30000) {
      showError(CORE_DOWN, 4);
    } else {
      showError(CORE_CRASHED, 3);
    }
  }
  const s = on ? t('Audio-Kern läuft') : t('Audio-Kern gestoppt');
  // live region: only a real change is announced
  if ($('core-status').textContent !== s) $('core-status').textContent = s;
  $('core-status').className = on ? 'core-status' : 'core-status off';
  $('settings-core').textContent = s;
  $('settings-core').className = $('core-status').className;
  $('start-core').hidden = on;
}

// ---------- setup ----------
const SNAP_PLUGS = {
  pipewire: t('PipeWire: damit Mixpilot Kanäle anlegen, Apps einsortieren und Effekte rechnen kann.'),
  'audio-record': t('Mikrofon: für Rauschunterdrückung und dein bearbeitetes "Mixpilot Mikrofon".'),
};

const CHECK_SVG = '<svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M2 6.5 5 9.5 10 3" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"></path></svg>';

async function runChecks() {
  const r = await invoke('setup_check');
  const core = await invoke('core_status').catch(() => false);
  const items = [];
  items.push(r.pipewire ? { kind: 'ok', text: t('PipeWire läuft') } : { kind: 'bad', text: t('PipeWire läuft nicht. Mixpilot braucht PipeWire (Standard ab Ubuntu 22.10).') });
  for (const name of r.conflicts) {
    items.push({ kind: 'warn', text: t('{0} läuft. Bitte schließen, sonst zieht es die App-Streams immer wieder zu sich und die Kanäle halten nicht.', name) });
  }
  if (r.snap && r.snap_missing.length) {
    const n = r.snap_missing.length;
    items.push({
      kind: 'bad',
      text: n === 1 ? t('Mixpilot braucht noch eine Freigabe vom System') : t('Mixpilot braucht noch {0} Freigaben vom System', n),
      sub: t('Snap-Apps laufen abgeschottet. Du erteilst die Freigaben einmal im Terminal, danach merkt sich das System sie.'),
      details: r.snap_missing.map((p) => SNAP_PLUGS[p] || p),
      cmd: r.snap_missing.map((p) => `sudo snap connect mixpilot:${p}`).join(' && '),
    });
  } else if (r.snap) {
    items.push({ kind: 'ok', text: t('Alle Snap-Freigaben sind erteilt') });
  }
  items.push(core ? { kind: 'ok', text: t('Audio-Kern läuft') } : { kind: 'bad', text: t('Audio-Kern läuft noch nicht'), sub: r.snap && r.snap_missing.length ? t('Er startet, sobald die Freigaben erteilt sind. Danach "Erneut prüfen" klicken.') : t('"Erneut prüfen" startet ihn.') });

  const ul = $('checks');
  ul.replaceChildren();
  for (const it of items) {
    const li = el('li', it.kind);
    const mark = el('span', 'mark');
    if (it.kind === 'ok') mark.innerHTML = CHECK_SVG;
    else mark.textContent = '!';
    const body = el('div', 'check-body');
    body.append(el('div', 'check-title', it.text));
    if (it.sub) body.append(el('p', 'hint', it.sub));
    if (it.details) {
      const list = el('ul', 'check-list');
      for (const d of it.details) list.append(el('li', null, d));
      body.append(list);
    }
    if (it.cmd) {
      const row = el('div', 'cmd-row');
      const code = el('code', null, it.cmd);
      const copy = el('button', 'btn small', t('Kopieren'));
      copy.addEventListener('click', async () => {
        try {
          await navigator.clipboard.writeText(it.cmd);
          copy.textContent = t('Kopiert');
        } catch {
          // clipboard blocked: select the text so Ctrl+C works
          const range = document.createRange();
          range.selectNodeContents(code);
          getSelection().removeAllRanges();
          getSelection().addRange(range);
          copy.textContent = t('Strg+C');
        }
        setTimeout(() => (copy.textContent = t('Kopieren')), 2000);
      });
      row.append(code, copy);
      body.append(row);
    }
    li.append(mark, body);
    ul.append(li);
  }
  // finishing needs a running core: it owns the settings file
  $('setup-done').disabled = !core;
  $('setup-done').title = core ? '' : t('Geht, sobald der Audio-Kern läuft');
}

// ---------- what's new ----------
// Shown once after an update. `version` stays null until the release that ships it sets it.
const NEWS = [
  {
    version: '0.1.1',
    title: 'Fehler melden ohne Umweg',
    items: [
      {
        art: 'error',
        title: 'Du schickst den Bericht selbst ab',
        points: [
          '„Auf GitHub melden“ öffnet den fertigen Bericht in deinem Browser, dort ist er öffentlich',
          '„Per E-Mail senden“ öffnet ihn in deinem Mailprogramm, so geht er nur an den Entwickler',
          'Mixpilot sendet dabei nichts mehr selbst, und der Snap braucht keinen Netzzugriff mehr',
          'Das Protokoll landet in der Zwischenablage, weil es nicht in den Bericht passt',
        ],
      },
    ],
  },
  {
    version: '0.1.0',
    title: 'Neue Oberfläche, zwei Looks',
    items: [
      {
        art: 'look',
        title: 'Such dir deinen Look aus',
        points: [
          'Der Look Mixpilot hat Tasten und Rahmen, Alternativ ist flach und ruhig',
          'Stell die Farben auf Bunt, dann bekommt jeder Kanal seine eigene',
          'Lieber Schwarz als Dunkelblau? Dann schalte den Dunkelmodus ein',
          'Das und den Fensterrahmen stellst du unter dem Zahnrad oben rechts ein',
        ],
      },
      {
        art: 'compact',
        title: 'Der Mixer in klein',
        points: [
          'Die Kompaktansicht zeigt nur die Regler, in einem kleinen Fenster',
          'Gut für den zweiten Bildschirm oder eine Ecke vom Desktop',
          'Du öffnest sie unten rechts im Mixer, zurück geht es über die Titelleiste',
        ],
      },
      {
        art: 'chain',
        title: 'Jedes Mikrofon merkt sich seine Einstellungen',
        points: [
          'Wechselst du vom Headset zum Tischmikrofon, stellt Mixpilot mit um',
          'Im Signalweg siehst du live, was jede Stufe mit deiner Stimme macht',
        ],
      },
    ],
  },
  {
    version: '0.0.9',
    title: 'Profile und ruhiger Chat',
    items: [
      {
        art: 'mixer',
        title: 'Ein Profil für jede Lage',
        text: 'Spiel, Film oder spät am Abend: Speicher deinen Klang unter einem Namen und hol ihn später mit einem Klick zurück. Die Profile findest du im Tab Automatik.',
      },
      {
        art: 'mute',
        title: 'Weniger Lärm im Chat',
        text: 'Lüfter und Tastaturen deiner Mitspieler hörst du kaum noch, wenn du im Tab Sound „Chat entrauschen“ einschaltest. Und schaltest du dein Mikrofon per Taste stumm, zeigt dir eine kurze Meldung, ob es aus oder an ist.',
      },
      {
        art: 'error',
        title: 'Fehler melden mit mehr Privatsphäre',
        text: 'Ein Fehlerbericht enthält erst mal nur, was du selbst schreibst. Systeminfos und Protokoll hängst du nur an, wenn du willst, und dein Benutzername und deine IP-Adresse bleiben draußen.',
      },
    ],
  },
  {
    version: '0.0.8',
    title: 'Stabileres Mikrofon, klarere Optik',
    items: [
      {
        art: 'mute',
        title: 'Mikrofon hält durch',
        text: 'Setzt das Mikrofon kurz aus oder wechselt das Standardgerät, blendet Mixpilot weich aus und wieder ein, statt zu knacken. Fällt das Mikrofon mitten im Spiel weg, bleibt der übrige Ton an und das Mikrofon kommt von selbst zurück.',
      },
      {
        art: 'mixer',
        title: 'Aufgeräumte Optik',
        text: 'Die Karten reichen bis zum unteren Fensterrand, alle Überschriften sehen gleich aus, und ein Punkt zeigt, ob Audio-Kern und Mikrofon laufen. Ist der Kern weg, fallen die Pegel auf null, statt stehen zu bleiben.',
      },
      {
        art: 'error',
        title: 'Weniger Stolperfallen',
        text: 'Seitliches Wischen auf dem Touchpad verstellt keine Regler mehr, Enter im Fehlerbericht löscht ihn nicht mehr, und der Autostart findet Mixpilot auch nach einem Update. Fehlt die Bibliothek fürs Tray-Symbol, startet Mixpilot ohne Tray statt gar nicht.',
      },
    ],
  },
  {
    version: '0.0.7',
    title: 'Ruhigere Nächte, klarere Fehler',
    items: [
      {
        art: 'mixer',
        title: 'Sauberer Klang, leisere Nächte',
        points: [
          'Nachts werden laute Stellen leiser, statt dass alles bis zu 12 dB lauter wird',
          'Bass, Klarheit und EQ übersteuern nicht mehr, der Limiter verzerrt keinen Bass',
          'Mit starkem Bass oder EQ spielt ein Kanal dafür leiser, dreh ihn etwas auf',
          'Ducking greift nach 100 ms statt nach fast 1 Sekunde, auch bei leisem Chat-Regler',
          'Nach einem Gerätewechsel hängt der Ton nicht mehr hinterher',
        ],
      },
      {
        art: 'mute',
        title: 'Stimme und Mikrofon',
        points: [
          'Neue Stimm-Presets: Podcast und Laptop-Mikro',
          'Der Auto-Pegel kriecht in Pausen nicht mehr hoch, Lacher fängt er in 10 ms ab',
          'Kommt 10 Sekunden kein Ton, nennt die Mikrofon-Seite das Gerät und den Ausweg',
          'Übersteuert das Mikrofon schon vor Mixpilot, sagt sie das auch',
          'Stummschalten wirkt ab dem ersten Moment',
          'Ohne Mikrofon hören die anderen Stille statt deinem Spielton',
        ],
      },
      {
        art: 'error',
        title: 'Fehler mit Ausweg',
        points: [
          'Fehlermeldungen sagen, was du tun kannst, etwa welches Gerät du prüfen solltest',
          '„Fehler melden“ öffnet den Bericht mit der Meldung schon ausgefüllt',
          'Fällt der Audio-Kern aus, sagt Mixpilot das sofort und nach 30 s, was zu tun ist',
          'Meldungen lassen sich schließen und gehen von selbst, wenn die Ursache weg ist',
          'Im Bericht kannst du jetzt auch Wünsche loswerden, ein Wunsch allein reicht',
        ],
      },
    ],
  },
  {
    version: '0.0.6',
    title: 'Leichter für alle',
    items: [
      {
        art: 'mixer',
        title: 'Mit Tastatur und Screenreader',
        text: 'Die Tabs wechseln mit den Pfeiltasten, Dialoge behalten den Fokus, jeder Regler sagt seinen Wert an und Fehler werden vorgelesen. Strg+Plus macht alles größer.',
      },
      {
        art: 'mute',
        title: 'Push-to-Mute hält',
        text: 'Ist der Desktop beim Anmelden noch nicht bereit oder startet sein Dienst für Tastenkürzel neu, verbindet sich die Taste von selbst wieder. Andere Apps können sie nicht mehr auslösen.',
      },
      {
        art: 'monitor',
        title: 'Ganzer Ton bei großem Puffer',
        text: 'Läuft PipeWire mit großem Puffer, kommt der Ton ohne Lücken an, auch beim Mithören. Ein hängender Audio-Kern wird auch bei geschlossenem Fenster ersetzt.',
      },
    ],
  },
  {
    version: '0.0.5',
    title: 'Stabiler im Alltag',
    items: [
      {
        art: 'mixer',
        title: 'Läuft einfach weiter',
        text: 'Startet PipeWire neu, ist der Ton nach Sekunden von selbst wieder da. Ein hängender Audiodienst friert Mixpilot nicht mehr ein, und doppelt gestartet läuft es trotzdem nur einmal.',
      },
      {
        art: 'monitor',
        title: 'Mithören ohne Aussetzer',
        text: 'Sind Mikrofon und Headset getrennte Geräte, laufen ihre Takte leicht auseinander. Mixpilot gleicht das aus, das Mithören bleibt sauber.',
      },
      {
        art: 'reset',
        title: 'Einstellungen in Sicherheit',
        text: 'Ist die Einstellungsdatei beschädigt, etwa nach einem Stromausfall, sichert Mixpilot sie, lädt eine funktionierende Fassung und sagt dir Bescheid.',
      },
    ],
  },
];

// LED columns like the level meters. Each art returns a step function the dialog calls every 70 ms.
function ledColumns(parent, cols, rows) {
  parent.style.setProperty('--rows', rows);
  return Array.from({ length: cols }, () => {
    const col = el('div', 'ledcol');
    const segs = Array.from({ length: rows }, () => col.appendChild(el('i')));
    parent.append(col);
    return segs;
  });
}

function headLeds(parent) {
  const rows = 7;
  const cols = ledColumns(parent, 4, rows);
  const level = cols.map(() => Math.random() * rows);
  return () => cols.forEach((segs, c) => {
    level[c] = Math.max(1, Math.min(rows, level[c] + (Math.random() - 0.5) * 3));
    // segments run bottom to top: blue, the top two amber
    segs.forEach((s, i) => {
      const h = rows - 1 - i;
      s.className = h < level[c] ? (h >= rows - 2 ? 'mid' : 'low') : '';
    });
  });
}

// The pictures are the real interface in miniature: same markup classes and styles, scaled down,
// and inert so nothing in them can be clicked. A transform and not zoom, WebKit keeps a minimum
// font size under zoom and the text would overflow.
function mini(box, scale, width, cls = 'card') {
  const stage = el('div', 'mini-ui');
  stage.inert = true;
  stage.dataset.scale = scale;
  stage.style.width = `${width * scale}px`;
  const root = el('div', cls);
  Object.assign(root.style, { width: `${width}px`, transform: `scale(${scale})`, transformOrigin: '0 0' });
  stage.append(root);
  box.append(stage);
  return root;
}

// a transform does not shrink the layout box, so the stage gets its height once the dialog is shown
function fitMinis() {
  document.querySelectorAll('.mini-ui').forEach((s) => (s.style.height = `${s.firstElementChild.offsetHeight * s.dataset.scale}px`));
}

// the push-to-mute part of the microphone tab: each key press flips aktiv and stumm
function muteArt(box) {
  const card = mini(box, 0.66, 400);
  const state = el('button', 'mono mic-state');
  const head = el('div', 'card-head');
  head.append(el('span', 'label', t('MIKROFON')), state);
  const meter = el('div', 'hmeter');
  const set = makeSegments(meter, 24);
  const row = el('div', 'meter-row');
  row.append(el('span', 'meter-label', t('Nach Bearbeitung')), meter);
  const sw = el('button', 'switch');
  sw.setAttribute('aria-checked', 'true');
  sw.append(el('span'));
  const ptm = el('div', 'card-head line');
  ptm.append(el('span', 'title small', 'Push-to-Mute'), sw);
  const key = el('button', 'btn small', t('Strg+Alt+M'));
  const keyRow = el('div', 'card-head');
  keyRow.append(el('span', 'title small', t('Taste')), key);
  card.append(head, row, ptm, keyRow);
  let tick = 0;
  let muted = true;
  let level = 0.6;
  return () => {
    const phase = tick++ % 40;
    if (phase === 0) {
      muted = !muted;
      state.textContent = muted ? t('stumm') : t('aktiv');
      state.disabled = !muted;
    }
    key.classList.toggle('pressed', phase < 3);
    level = Math.max(0.35, Math.min(0.85, level + (Math.random() - 0.45) * 0.2));
    set(muted ? 0 : level);
  };
}

// the mixer strips as they are in the mixer tab, meters moving
function mixerArt(box) {
  const strips = mini(box, 0.33, 800, 'strips');
  const steps = [];
  const strip = (id, label, vol, val, eq, app) => {
    const master = id === 'master';
    const root = el('div', master ? 'strip master' : 'strip');
    const head = el('div', 'strip-head');
    head.innerHTML = `<svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true"><path d="${ICONS[id]}"></path></svg>`;
    head.append(el('span', 'strip-name', label), el('span', 'dot on'));
    const meter = el('div', 'meter');
    const cl = el('div', 'col');
    const cr = el('div', 'col');
    meter.append(cl, cr);
    const setL = makeSegments(cl, 52);
    const setR = makeSegments(cr, 52);
    const fader = el('input', 'fader');
    Object.assign(fader, { type: 'range', min: 0, max: 100, value: vol });
    const fwrap = el('div', 'fwrap');
    fwrap.append(fader);
    const body = el('div', 'strip-body');
    body.append(meter, fwrap);
    const value = el('input', 'num value');
    value.value = val;
    const btns = el('div', 'btns');
    const mute = el('button', 'mute');
    mute.innerHTML = MUTE_ICON;
    btns.append(mute);
    const apps = el('div', 'appchips');
    apps.append(el('span', null, master ? t('Ausgabegerät') : app));
    if (!master && !app) apps.replaceChildren();
    root.append(head, apps, body, value, btns);
    if (master) mute.append(t('Stumm'));
    else {
      const chip = el('button', 'eqchip');
      chip.append(el('span', null, eq));
      chip.insertAdjacentHTML('beforeend', CHEVRON);
      btns.append(chip);
    }
    let l = 0.4 + Math.random() * 0.4;
    steps.push(() => {
      l = Math.max(0.25, Math.min(0.95, l + (Math.random() - 0.5) * 0.12));
      setL(l);
      setR(Math.max(0, l - 0.04));
    });
    return root;
  };
  strips.append(
    strip('game', 'Game', 88, '-2.2 dB', 'Gaming', 'SuperTuxKart'),
    strip('chat', 'Chat', 100, '0.0 dB', t('Stimme'), 'Discord'),
    strip('media', 'Media', 78, '-7.8 dB', 'Flat', 'Firefox'),
    strip('music', t('Musik'), 70, '-9.3 dB', 'Flat', 'Spotify'),
    strip('aux', 'Aux', 60, '-13.3 dB', 'Flat', ''),
    el('div', 'sep'),
    strip('master', 'Master', 68, '68 %'),
  );
  return () => steps.forEach((s) => s());
}

// the microphone meters with monitoring on, both moving without a gap
function monitorArt(box) {
  const card = mini(box, 0.66, 400);
  const head = el('div', 'card-head');
  const state = el('button', 'mono mic-state', t('aktiv'));
  state.disabled = true;
  head.append(el('span', 'label', t('MIKROFON')), state);
  const meters = [t('Eingang'), t('Nach Bearbeitung')].map((label) => {
    const meter = el('div', 'hmeter');
    const row = el('div', 'meter-row');
    row.append(el('span', 'meter-label', label), meter);
    card.append(row);
    return makeSegments(meter, 24);
  });
  const sw = el('button', 'switch');
  sw.setAttribute('aria-checked', 'true');
  sw.append(el('span'));
  const mon = el('div', 'card-head line');
  mon.append(el('span', 'title small', t('Mithören')), sw);
  card.prepend(head);
  card.append(mon);
  let level = 0.6;
  return () => {
    level = Math.max(0.35, Math.min(0.85, level + (Math.random() - 0.45) * 0.2));
    meters[0](level);
    meters[1](Math.max(0, level - 0.08));
  };
}

// the note the window shows after the core replaced a damaged settings file
function resetArt(box) {
  const dialog = mini(box, 0.48, 580, 'dialog');
  // a real dialog is capped to the window height, the miniature is not
  Object.assign(dialog.style, { maxHeight: 'none', overflow: 'visible' });
  const actions = el('div', 'actions');
  actions.append(el('button', 'btn primary', t('Alles klar')));
  dialog.append(
    el('h1', null, t('Einstellungen ersetzt')),
    el('p', null, t('Die Einstellungsdatei konnte nicht gelesen werden. Mixpilot hat sie gesichert und eine funktionierende Fassung geladen. Prüf kurz, ob alles passt.')),
    el('p', 'mono path', '~/.config/mixpilot/config.json.broken-20261016-121503'),
    actions,
  );
  return () => {};
}

function errorArt(box) {
  const banner = mini(box, 0.5, 520, 'error');
  banner.append(t('Wiedergabe fehlgeschlagen'), el('span', 'error-hint', t(HINTS['Wiedergabe fehlgeschlagen'])), el('button', 'error-report', t('Fehler melden')));
  return () => {};
}

const newsShot = (name) => `news/${name}-${LANG === 'de' ? 'de' : 'en'}.png`;

const shotArt = (name, width, height) => (box) => {
  box.append(Object.assign(el('img', 'shot'), { src: newsShot(name), alt: '', width, height }));
  return () => {};
};

function lookArt(box) {
  const art = el('div', 'lookart');
  art.inert = true;
  const states = [['mixpilot', t('Look'), 'Mixpilot'], ['alt', t('Look'), t('Alternativ')], ['color', t('Farben'), t('Bunt')], ['dark', t('Dunkelmodus'), t('an')]];
  [...states, states[0]].forEach(([file, name, value], n) => {
    const steps = el('div', 'steps');
    states.forEach((_, i) => steps.append(el('i', i === n % states.length ? 'on' : null)));
    const cap = el('div', 'lookcap');
    cap.append(el('span', null, name), el('b', null, value), steps);
    const img = el('img');
    img.src = newsShot(`look-${file}`);
    img.alt = '';
    const layer = el('div', 'looklayer');
    layer.append(img, cap);
    art.append(layer);
  });
  art.append(el('i', 'lookedge'));
  box.append(art);
  return () => {};
}

const NEWS_ART = { mute: muteArt, mixer: mixerArt, monitor: monitorArt, reset: resetArt, error: errorArt, look: lookArt, compact: shotArt('compact', 123, 112), chain: shotArt('chain', 288, 102) };
let newsTimer = null;

function openNews(entry) {
  $('news-leds-l').replaceChildren();
  $('news-leds-r').replaceChildren();
  const steps = [headLeds($('news-leds-l')), headLeds($('news-leds-r'))];
  $('news-logo').replaceChildren(document.querySelector('.brand svg').cloneNode(true));
  $('news-version').textContent = entry.version ? t('Version {0}: {1}', entry.version, t(entry.title)) : t(entry.title);
  const list = $('news-items');
  list.replaceChildren();
  for (const it of entry.items) {
    const row = el('div', 'news-item');
    const art = el('div', 'news-art');
    steps.push(NEWS_ART[it.art](art));
    const text = el('div', 'news-text');
    const body = it.points ? el('ul', 'hint') : el('p', 'hint', t(it.text));
    for (const p of it.points || []) body.append(el('li', null, t(p)));
    text.append(el('h2', null, t(it.title)), body);
    row.append(art, text);
    list.append(row);
  }
  const step = () => steps.forEach((s) => s());
  step();
  clearInterval(newsTimer);
  if (!matchMedia('(prefers-reduced-motion: reduce)').matches) newsTimer = setInterval(step, 70);
  openDialog($('news'));
  fitMinis();
}

function closeNews() {
  clearInterval(newsTimer);
  closeDialog($('news'));
}

// The about dialog shows the notes of this version, or the newest ones in a development build.
async function showNews() {
  const a = await invoke('app_info').catch(() => null);
  const entry = NEWS.find((n) => !n.version || n.version === a?.version) || NEWS[0];
  openNews(entry);
}

async function newsAfterUpdate() {
  const a = await invoke('app_info').catch(() => null);
  if (!a || cfg.seen_version === a.version) return;
  cfg.seen_version = a.version;
  save();
  const entry = NEWS.find((n) => n.version === a.version);
  if (entry) openNews(entry);
}

// ---------- start ----------
async function loadConfig(tries) {
  for (let i = 0; i < tries; i++) {
    const c = await invoke('get_config').catch(() => null);
    if (c) return c;
    await sleep(150);
  }
  return null;
}

// title bar and device pickers work from the first moment, also during setup
function bindChrome() {
  const win = window.__TAURI__.window?.getCurrentWindow?.();
  $('win-min').addEventListener('click', () => win?.minimize());
  $('win-max').addEventListener('click', () => win?.toggleMaximize());
  $('win-close').addEventListener('click', () => win?.close());
  if (win) {
    const square = async () => document.documentElement.classList.toggle('square', (await win.isMaximized()) || (await win.isFullscreen()));
    square();
    win.onResized(square);
  }
  const info = $('support-info');
  $('support').addEventListener('click', () => openDialog(info));
  $('support-cancel').addEventListener('click', () => closeDialog(info));
  dismissOn(info, () => closeDialog(info));
  $('support-go').addEventListener('click', () => {
    closeDialog(info);
    invoke('open_support').catch(showError);
  });
  const reset = $('reset-info');
  const closeReset = async () => {
    closeDialog(reset);
    // ask first: a pollConfig during the wait still sees the same note and does not reopen it
    const version = cfg.seen_version ?? (await invoke('app_info').catch(() => null))?.version;
    // null tells set_config the note was shown; the file had been in use, so setup is not needed
    cfg.config_reset = null;
    cfg.setup_done = true;
    cfg.seen_version = version;
    save();
  };
  $('reset-ok').addEventListener('click', closeReset);
  reset.addEventListener('keydown', (e) => { if (e.key === 'Escape') closeReset(); });
  $('bug').addEventListener('click', () => invoke('open_bug_report').catch(showError));
  const about = $('about');
  const closeAbout = () => closeDialog(about);
  $('about-btn').addEventListener('click', async () => {
    const a = await invoke('app_info').catch(() => null);
    if (a) {
      $('about-version').textContent = t('Version {0}, {1}', a.version, a.package);
      $('about-contact').textContent = t('Kontakt: {0}', a.email);
    }
    $('licenses-box').open = false;
    openDialog(about);
  });
  $('about-close').addEventListener('click', closeAbout);
  dismissOn(about, closeAbout);
  $('licenses-box').addEventListener('toggle', async () => {
    // the dialog has no room for both: the license texts take the place of privacy and credits
    about.classList.toggle('licenses-open', $('licenses-box').open);
    if ($('licenses').textContent) return;
    $('licenses').textContent = await fetch('third-party-licenses.txt').then((r) => r.text()).catch(() => '');
  });
  $('quit').addEventListener('click', () => invoke('quit_app'));
  $('about-news').addEventListener('click', showNews);
  const news = $('news');
  $('news-close').addEventListener('click', closeNews);
  dismissOn(news, closeNews);
  $('start-core').addEventListener('click', async () => {
    await invoke('ensure_core').catch(showError);
    setTimeout(pollCore, 600);
  });
  bindDevices();
}

let initialized = false;
async function init() {
  if (initialized) return;
  initialized = true;
  defaults(cfg);
  const box = $('strips');
  for (const [id, label] of CHANNELS) (id === 'game' || id === 'chat' ? $('pair-strips') : box).append(strip(id, label, false));
  box.append(el('div', 'sep'), strip('master', 'Master', true));
  buildCompact();
  // a rotated range keeps its horizontal width, so the fader length follows the strip height by hand
  const fit = new ResizeObserver((entries) => entries.forEach(({ target: w }) => {
    const h = w.clientHeight;
    Object.assign(w.firstElementChild.style, { width: `${h}px`, left: `${(44 - h) / 2}px`, top: `${(h - 44) / 2}px` });
  }));
  // each wrapper on its own: app chips change a strip's inner height while #strips stays the same
  $('tab-mixer').querySelectorAll('.fwrap').forEach((w) => fit.observe(w));
  // dragging catches at every quarter; keys and the wheel still reach every value
  let cmDrag = false;
  $('chatmix').addEventListener('pointerdown', () => (cmDrag = true));
  for (const ev of ['pointerup', 'pointercancel', 'blur']) addEventListener(ev, () => (cmDrag = false));
  bindRange('chatmix', () => cfg.chatmix, (v) => {
    const q = Math.round(v / 25) * 25;
    if (cmDrag && Math.abs(v - q) <= 4) $('chatmix').value = v = q;
    cfg.chatmix = v;
  });
  $('to-history').addEventListener('click', () => { $('tabbtn-auto').click(); $('history').scrollIntoView(); });
  const soon = $('soon');
  $('add-channel').addEventListener('click', () => openDialog(soon));
  $('soon-ok').addEventListener('click', () => closeDialog(soon));
  dismissOn(soon, () => closeDialog(soon));
  painters.push(paintCardsMixer);
  buildSettings();
  buildSound();
  buildMic();
  buildAuto();
  buildProfiles();
  for (const b of document.querySelectorAll('.tab')) {
    b.addEventListener('click', () => {
      eqLeave();
      tab = b.dataset.tab;
      editFor = null;
      document.querySelectorAll('.tab').forEach((t) => { t.setAttribute('aria-selected', String(t === b)); t.tabIndex = t === b ? 0 : -1; });
      document.querySelectorAll('.page').forEach((p) => (p.hidden = p.id !== `tab-${tab}`));
      $('settings-btn').setAttribute('aria-pressed', 'false');
    });
  }
  // the settings are a page without a tab: the gear opens it, any tab leaves it
  $('settings-btn').addEventListener('click', async () => {
    eqLeave();
    tab = 'settings';
    document.querySelectorAll('.tab').forEach((t) => t.setAttribute('aria-selected', 'false'));
    document.querySelectorAll('.page').forEach((p) => (p.hidden = p.id !== 'tab-settings'));
    $('settings-btn').setAttribute('aria-pressed', 'true');
    const a = await invoke('app_info').catch(() => null);
    if (a) {
      $('settings-version').textContent = a.version;
      $('settings-version').title = t('Version {0}, {1}', a.version, a.package);
    }
  });
  // arrow keys move between the tabs, Tab leaves the row
  document.querySelector('.tablist').addEventListener('keydown', (e) => {
    const tabs = [...document.querySelectorAll('.tab')];
    const i = tabs.indexOf(document.activeElement);
    const j = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: tabs.length - 1 }[e.key];
    if (j === undefined) return;
    e.preventDefault();
    const b = tabs[(j + tabs.length) % tabs.length];
    b.click();
    b.focus();
  });
  document.addEventListener('click', (e) => { if (eqMenu && !eqMenu.box.contains(e.target)) closeEqMenu(); });
  addEventListener('resize', () => closeEqMenu());
  paintAll();
  paintApps();
  await refreshDevices();
  setInterval(tick, 50);
  setInterval(() => (document.hidden && !Object.keys(cfg?.device_profiles || {}).length) || refreshDevices(), 5000);
  painters.push(paintDevProfiles);
  setInterval(pollConfig, 1000);
  document.addEventListener('visibilitychange', pollConfig);
  pollMaster();
  setInterval(pollMaster, 400);
}

// First start (or a snap without its permissions yet): the setup dialog works without a config;
// "Fertig" waits for the core, which creates the settings.
async function openSetup() {
  openDialog($('setup'));
  // device choices made before the config existed move into it once, the pickers show them from there on
  const adoptConfig = async () => {
    if (cfg) return;
    cfg = await loadConfig(10);
    for (const k of ['output', 'input']) if (cfg && pending[k]) cfg[k] = pending[k];
  };
  $('recheck').addEventListener('click', async () => {
    await invoke('ensure_core').catch(() => {});
    await sleep(800);
    await adoptConfig();
    await refreshDevices();
    runChecks().catch(showError);
  });
  $('setup-done').addEventListener('click', async () => {
    await adoptConfig();
    if (!cfg) return runChecks();
    await invoke('set_autostart', { on: $('setup-autostart').checked }).catch(showError);
    cfg.setup_done = true;
    // a fresh install has nothing to catch up on
    cfg.seen_version = (await invoke('app_info').catch(() => null))?.version;
    save();
    closeDialog($('setup'));
    await init();
  });
  // after the handlers, so a failing check never leaves the buttons dead
  await refreshDevices();
  await runChecks().catch(showError);
}

async function main() {
  translatePage();
  bindChrome();
  pollCore();
  setInterval(pollCore, 2000);
  await invoke('ensure_core').catch(() => {});
  // the core writes the config on its first start
  cfg = await loadConfig(14);
  if (cfg && (cfg.setup_done || cfg.config_reset)) {
    await init();
    if (cfg.config_reset) showReset(cfg.config_reset);
    else newsAfterUpdate();
  } else await openSetup();
}

// The core kept an unreadable settings file under this name and put a working one in its place.
// Language, import and reset change more than the painters cover: load the page again in the right language.
async function reloadPage() {
  const c = await invoke('get_config').catch(() => null);
  const sys = window.MIXPILOT_SYS_LANG || (navigator.language.startsWith('de') ? 'de' : 'en');
  location.replace(`${location.pathname}?lang=${c?.lang || sys}`);
}

function buildSettings() {
  const pick = (id, options, get, set) => {
    const s = $(id);
    for (const [v, label] of options) s.add(new Option(label, v));
    s.addEventListener('change', change(() => set(s.value)));
    painters.push(() => (s.value = get()));
  };
  pick('on-close', [['', t('Im Hintergrund')], ['quit', t('Mixpilot beenden')]], () => (cfg.close_quits ? 'quit' : ''), (v) => (cfg.close_quits = v === 'quit'));
  pick('motion', [['full', t('Voll')], ['reduced', t('Reduziert')], ['off', t('Aus')]], () => cfg.motion, (v) => (cfg.motion = v));
  painters.push(() => (document.documentElement.dataset.motion = cfg.motion));
  pick('colors', [['color', t('Bunt')], ['classic', 'Mixpilot']], () => cfg.colors, (v) => (cfg.colors = v));
  pick('look', [['mixpilot', 'Mixpilot'], ['alt', t('Alternativ')]], () => cfg.look, (v) => (cfg.look = v));
  bindSwitch('dark', () => cfg.dark === true, (v) => (cfg.dark = v));
  pick('frame', [['theme', t('Designfarbe')], ['silver', t('Silber')], ['off', t('Aus')]], () => cfg.frame || 'theme', (v) => (cfg.frame = v));
  painters.push(() => applyLook(cfg));
  bindSwitch('bug-attach', () => cfg.bug_attach, (v) => (cfg.bug_attach = v));
  const lang = $('lang');
  for (const [v, label] of [['', t('System')], ['de', 'Deutsch'], ['en', 'English']]) lang.add(new Option(label, v));
  painters.push(() => (lang.value = cfg.lang || ''));
  lang.addEventListener('change', async () => {
    cfg.lang = lang.value;
    clearTimeout(saveTimer);
    await invoke('set_config', { cfg }).then(reloadPage, showError);
  });
  $('to-profiles').addEventListener('click', () => { $('tabbtn-auto').click(); $('profile').focus(); });
  $('export').addEventListener('click', () => invoke('export_config').catch(showError));
  $('import').addEventListener('click', async () => {
    clearTimeout(saveTimer);
    frozen = true;
    if (await invoke('import_config').catch((e) => (showError(e), false))) reloadPage();
    else frozen = false;
  });
  const ask = $('reset-ask');
  const closeAsk = () => closeDialog(ask);
  dismissOn(ask, closeAsk);
  $('reset').addEventListener('click', () => openDialog(ask));
  $('reset-no').addEventListener('click', closeAsk);
  $('reset-yes').addEventListener('click', async () => {
    clearTimeout(saveTimer);
    frozen = true;
    await invoke('reset_config').then(reloadPage, (e) => { frozen = false; closeAsk(); showError(e); });
  });
}

function showReset(path) {
  cfg.config_reset = path;
  $('reset-file').textContent = path;
  openDialog($('reset-info'));
}

main().catch(showError);
