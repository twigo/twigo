---
paths:
  - "Cargo.toml"
  - "apps/devhost/Cargo.toml"
---

# The workspace

- The app never depends on `apps/devhost`, and no Tauri reaches the development host's tree: `cargo tree -p twigo-devhost -e all -i tauri` finds no such package.
