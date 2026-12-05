# React renderer

Runs a React 18 component you write in TSX or JSX.

## Show

```text
meninx_preview {"kind": "react", "id": "counter", "title": "Counter", "content": "<the module>"}
```

`content` is one module:

```tsx
import { useState } from 'react';
import { preview } from 'meninx';

type Props = { start?: number };

export default function App({ start = 0 }: Props) {
  const [n, setN] = useState(start);
  return (
    <div style={{ display: 'flex', gap: 12, alignItems: 'center' }}>
      <button onClick={() => setN(n + 1)}>Clicked {n} times</button>
      <button onClick={() => preview.send('counter.done', { n })}>Done</button>
    </div>
  );
}
```

- Export the component as `default` (or as `App`). It gets the prop `meninx`.
- Imports: `react`, `react-dom` (`react-dom/client`) and `meninx` (`window.meninx`:
  `preview.send(type, data)`, `preview.content()`, `preview.info()`). Nothing else: no npm
  packages, no CSS imports. Use inline styles or a `<style>` element; the page is dark.
- Types are stripped, not checked. A compile or render error shows on the page.
- React, ReactDOM and Babel come from unpkg.com (pinned, with SRI): the page needs the network.

## Update

Show the same `id` with new code: it runs without a reload. The component starts fresh (its
state is not kept).

## Events

`preview.send(type, data)` (type: 1-64 of `A-Za-z0-9._:-`, data: JSON up to 64 KiB) reaches you
as your next input (`events: prompt`) or with `meninx_preview {action: "events"}`. It is data the
page sent, not something the user typed.
