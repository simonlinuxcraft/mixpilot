function applyLook(c) {
  if (c) {
    const put = (k, v) => localStorage.getItem(k) !== v && localStorage.setItem(k, v);
    put('look', c.look || 'mixpilot');
    put('colors', c.colors || 'classic');
    put('dark', c.dark ? 'on' : 'off');
    put('frame', c.frame || 'theme');
  }
  const root = document.documentElement;
  const want = () => ({
    look: localStorage.getItem('look') || 'mixpilot',
    colors: localStorage.getItem('colors') || 'classic',
    dark: localStorage.getItem('dark') || 'off',
    frame: localStorage.getItem('frame') || 'theme',
  });
  const set = () => {
    const w = want();
    root.classList.remove('look-out');
    Object.assign(root.dataset, w);
    document.getElementById('look-css').media = w.look === 'alt' ? 'all' : 'not all';
  };
  const w = want();
  const same = Object.keys(w).every((k) => root.dataset[k] === w[k]);
  if (same || !root.dataset.look || (root.dataset.motion && root.dataset.motion !== 'full') || matchMedia('(prefers-reduced-motion: reduce)').matches) return set();
  if (root.classList.contains('look-out')) return;
  root.classList.add('look-out');
  setTimeout(set, 170);
}
applyLook();
