(() => {
  const root = document.documentElement;
  if (root) {
    root.style.setProperty('visibility', 'hidden', 'important');
    root.style.setProperty('background', '#000', 'important');
  }
  const unhideFallback = setTimeout(() => {
    if (root) root.style.setProperty('visibility', 'visible', 'important');
  }, 30000);

  const params = new URLSearchParams(location.search);
  const sandbox = params.get('mode') === 'sandbox';
  let lastClick = 0;

  const findStartButton = () => {
    const story = document.querySelector('#hero-launch-btn');
    if (!story) return null;
    if (!sandbox) return story;
    const buttons = [...document.querySelectorAll('button, a')];
    return buttons.find((button) => /sandbox/i.test(button.textContent || '')) || story;
  };

  const stripToGame = () => {
    const frame = document.querySelector('#game-surface iframe');
    if (!frame) return false;
    const surface = frame.closest('#game-surface') || frame.parentElement;
    if (!surface) return false;

    const ancestors = new Set();
    let node = surface;
    while (node && node !== document.body) {
      ancestors.add(node);
      node = node.parentElement;
    }

    const walk = (element) => {
      if (element === surface) return;
      if (ancestors.has(element)) {
        element.style.setProperty('display', 'contents', 'important');
        for (const child of [...element.children]) walk(child);
        return;
      }
      element.style.setProperty('display', 'none', 'important');
    };
    for (const child of [...document.body.children]) walk(child);

    const important = (element, styles) => {
      for (const [property, value] of Object.entries(styles)) {
        element.style.setProperty(property, value, 'important');
      }
    };
    important(document.documentElement, { overflow: 'hidden', background: '#000', visibility: 'visible' });
    important(document.body, { margin: '0', padding: '0', overflow: 'hidden', background: '#000', visibility: 'visible' });
    important(surface, {
      position: 'fixed',
      inset: '0',
      width: '100vw',
      height: '100vh',
      'aspect-ratio': 'auto',
      'max-width': 'none',
      'max-height': 'none',
      display: 'block',
      overflow: 'hidden',
      background: '#000',
      'z-index': '2147483647',
    });
    important(frame, {
      position: 'absolute',
      inset: '0',
      width: '100%',
      height: '100%',
      border: '0',
      display: 'block',
    });
    return true;
  };

  const tick = () => {
    if (stripToGame()) {
      clearInterval(timer);
      clearTimeout(unhideFallback);
      return;
    }
    const now = Date.now();
    if (now - lastClick < 400) return;
    const button = findStartButton();
    if (button) {
      button.click();
      lastClick = now;
    }
  };
  const timer = setInterval(tick, 100);
  tick();
})();
