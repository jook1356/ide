// React renderer for Meninx previews: the content is a TSX / JSX module; its default export (or
// `App`) is drawn with React 18. Showing the same preview id again runs the new code without a
// reload.
'use strict';
(() => {
  const rootEl = document.getElementById('root');
  const errorEl = document.getElementById('error');
  let root = null;

  function fail(e) {
    if (root) {
      root.unmount();
      root = null;
    }
    errorEl.textContent = e && e.stack ? String(e.stack) : String(e);
    errorEl.hidden = false;
  }

  /** Errors thrown while rendering show instead of a blank page. */
  class Boundary extends React.Component {
    constructor(p) {
      super(p);
      this.state = { error: null };
    }
    static getDerivedStateFromError(error) {
      return { error };
    }
    render() {
      if (this.state.error) {
        return React.createElement('pre', { id: 'error' }, String(this.state.error.stack || this.state.error));
      }
      return this.props.children;
    }
  }

  const MODULES = () => ({
    react: React,
    'react-dom': ReactDOM,
    'react-dom/client': ReactDOM,
    meninx: window.meninx,
  });

  function load(code) {
    const out = Babel.transform(String(code), {
      filename: 'preview.tsx',
      presets: [
        ['typescript', { isTSX: true, allExtensions: true }],
        ['react', { runtime: 'classic' }],
      ],
      plugins: ['transform-modules-commonjs'],
    }).code;
    const mods = MODULES();
    const require = (name) => {
      if (!(name in mods)) throw new Error(`cannot import "${name}" (available: ${Object.keys(mods).join(', ')})`);
      return mods[name];
    };
    const module = { exports: {} };
    new Function('require', 'module', 'exports', 'React', out)(require, module, module.exports, React);
    const e = module.exports;
    const C = e.default || e.App || (typeof e === 'function' ? e : null);
    if (typeof C !== 'function') throw new Error('export a component: `export default function App() { ... }`');
    return C;
  }

  function draw(code) {
    let C;
    try {
      C = load(code);
    } catch (e) {
      fail(e);
      return;
    }
    errorEl.hidden = true;
    if (!root) root = ReactDOM.createRoot(rootEl);
    // A new component each time: React starts it fresh (its state does not carry over).
    root.render(React.createElement(Boundary, { key: Math.random() }, React.createElement(C, { meninx: window.meninx })));
  }

  async function start() {
    if (!window.React || !window.ReactDOM || !window.Babel) {
      fail('React or Babel did not load (they come from unpkg.com: is the network reachable?)');
      return;
    }
    const m = window.meninx;
    if (!m || !m.preview) {
      fail('Open this page as a Meninx preview (kind "react").');
      return;
    }
    m.preview.onUpdate(draw);
    try {
      draw(await m.preview.content());
    } catch (e) {
      fail(e);
    }
  }
  start();
})();
