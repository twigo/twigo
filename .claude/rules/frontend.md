---
paths:
  - "apps/**"
  - "packages/**"
---

# Frontend

- Contributions are data: editors, places of the side bar ([side bar](side-bar.md)), watermarks, what waits for the person (`Wait`), menu items, quick-pick items and column rules are descriptors that the workbench renders ([decision](../../docs/decisions/frontend-architecture.md)).
- Act on objects and the workbench only through commands; place them in menus and render menus with `workbench.actions(menu, lookup)` and the `ui` action renderers; a view's display choices (columns, grouping) are `Action`s built from its data; never a hand-built menu.
- Draw every recurring pattern (dots, counts, keys, buttons, menus, fields, rows, sections, empty states) with a `ui` primitive; feature code colours text only through the text roles and tones and otherwise only lays things out.
- Map Kubernetes values to a `Tone` as data in `packages/kube`; `ui` draws the tone.
- Keep editor state in a service keyed by the editor's URI, not in component state.
- Lists are `ui`'s `DataGrid` and `PlaceList`, and a tree of another look takes its cursor from `useTreeCursor`, all driven by the workbench's list service.
- Build a `ListQuery` with `listQuery()` from `@twigo/protocol`, never as a literal, so a field the wire gains is added in one place; read a list's first rows once with `list_query`, not with a `ListView` closed after them.
