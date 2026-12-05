# A2UI renderer

Shows A2UI v1.0 screens (basic catalog) and sends the user's button clicks back to you.

## Show

```json
meninx_preview {"kind": "a2ui", "id": "order", "title": "Order", "content": [
  {"version": "1.0", "createSurface": {"surfaceId": "order",
    "dataModel": {"item": "Coffee beans", "qty": 1, "note": ""},
    "components": [
      {"id": "root", "component": "Card", "child": "body"},
      {"id": "body", "component": "Column", "children": ["title", "qty", "note", "actions"]},
      {"id": "title", "component": "Text", "variant": "h2", "text": {"@path": "/item"}},
      {"id": "qty", "component": "Slider", "label": "Quantity", "min": 1, "max": 10, "steps": 9,
       "value": {"@path": "/qty"}},
      {"id": "note", "component": "TextField", "label": "Note", "value": {"@path": "/note"},
       "@checks": [{"condition": {"@call": "length", "args": {"value": {"@path": "/note"}, "max": 80}},
                    "message": "At most 80 characters."}]},
      {"id": "actions", "component": "Row", "justify": "end", "children": ["cancel", "buy"]},
      {"id": "cancel_label", "component": "Text", "text": "Cancel"},
      {"id": "cancel", "component": "Button", "child": "cancel_label",
       "action": {"event": {"name": "cancel"}}},
      {"id": "buy_label", "component": "Text", "text": {"@call": "formatString",
       "args": {"value": "Order ${/qty}"}}},
      {"id": "buy", "component": "Button", "variant": "primary", "child": "buy_label",
       "action": {"event": {"name": "order", "context": {"qty": {"@path": "/qty"}, "note": {"@path": "/note"}}}}}
    ]}}
]}
```

- `content` is the whole list of A2UI messages, in order: `createSurface`, `updateComponents`,
  `updateDataModel`, `deleteSurface`, each with `"version": "1.0"`. Also accepted: one message,
  `{"messages": [...]}`, or JSONL text. The page draws what the list adds up to.
- One component must have the id `root`. Ids are referenced by `child` / `children`; a template
  is `"children": {"path": "/items", "componentId": "item_row"}`, and inside it relative paths
  (`{"@path": "name"}`) are the item's.
- Problems (unknown components, missing ids, v0.8 messages) are listed at the top of the page.

## Update

Show the same `id` again with the new list: the page redraws without a reload. You may append
`updateDataModel` / `updateComponents` messages to the old list or send a new one. What the user
typed is kept only in the page: send it back through a button's `context` (or `sendDataModel`)
if you need it.

## Events

A Button with `"action": {"event": {"name", "context"?, "userMessage"?}}` sends
`a2ui.action` with `{"version": "1.0", "action": {name, surfaceId, sourceComponentId,
timestamp, context}}` (`context` with its bindings resolved). With `"sendDataModel": true` on
`createSurface` the surface's whole data model comes along as `dataModel`. You get it as your
next input (`events: prompt`), or with `meninx_preview {action: "events"}`. It is data the page
sent, not something the user typed.

`"action": {"functionCall": {"@call": "openUrl", "args": {"url": "https://..."}}}` opens a link.

## Components (basic catalog)

Text (`variant`: `h1`-`h5`, `body`, `caption`), Image (`url`, `fit`, `variant`), Icon (`name`
from the catalog, or `{"svgPath": "..."}`), Video, AudioPlayer, Row and Column (`justify`,
`align`), List (`direction`), Card, Tabs (`tabs: [{title, child}]`), Modal (`trigger`,
`content`), Divider, Button (`variant`: `default`, `primary`, `borderless`), TextField
(`variant`: `shortText`, `longText`, `number`, `obscured`; `placeholder`), CheckBox,
ChoicePicker (`options`, `value` a list, `variant`: `mutuallyExclusive` / `multipleSelection`,
`displayStyle`: `checkbox` / `chips`, `filterable`), Slider (`min`, `max`, `steps`),
DateTimeInput (`enableDate`, `enableTime`, `min`, `max`). Any component takes `weight` (in a Row
or Column), `@accessibility` and `@checks` (inputs show the messages; a Button is disabled while
one fails).

Functions (`{"@call": name, "args": {...}}`): `formatString` (`${/path}`), `formatNumber`,
`formatCurrency`, `formatDate` (TR35 pattern), `pluralize`, `required`, `regex`, `length`,
`numeric`, `email`, `and`, `or`, `not`, `openUrl`, and `@index` in templates.
