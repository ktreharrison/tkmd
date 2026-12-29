# tkmd Design System

Canonical color, typography, and layout tokens for `tkmd` CLI output, documentation, and SVG assets. Anchored 1:1 to the ANSI true-color palette already defined in `src/lib.rs` and `src/analytics.rs`, matching the terminal screenshots and `assets/demo.gif`.

---

## 1. Visual Direction

Calm, editorial dark-charcoal minimalism:
- **Flat surfaces, hairline borders** (`1px`), generous breathing room.
- **Typography-first hierarchy** pairing clean system sans with crisp monospace for IDs and commands.
- **Color strictly encodes meaning** (status, trust boundary, critical path), never decoration.

---

## 2. Color Tokens

### Surfaces & Borders

| Token | Hex | Usage |
| :--- | :--- | :--- |
| `canvas` | `#1a1b26` | Outer frame background (matches terminal theme) |
| `surface` | `#212330` | Primary panels, stage containers, logo card |
| `inset` | `#15161f` | Nested rows, window title bars |
| `border` | `#2d3042` | Hairline container borders |
| `divider` | `#262838` | Subtle internal rules and column separators |

### Ink (Typography)

| Token | Hex | Usage |
| :--- | :--- | :--- |
| `ink-primary` | `#e6e8f0` | Headlines, task IDs, primary labels |
| `ink-secondary` | `#8c92ac` | Subtitles, descriptions, inactive states |
| `ink-muted` | `#5e647d` | Metadata, helper text, dashed inactive nodes |

### Semantic Accents (1:1 with CLI ANSI RGB)

| Token | Hex | RGB (ANSI) | Meaning |
| :--- | :--- | :--- | :--- |
| `aqua` | `#56b6c2` | `86, 182, 194` | Brand accent (`md`), active agent, session resume (`tk u`) |
| `lavender` | `#c678dd` | `198, 120, 221` | `pending-close` Review Gate & Human Boundary (focal accent) |
| `sage` | `#98c379` | `152, 195, 121` | `done`, `eval` passed, auto-unblocked cascade |
| `coral` | `#e06c75` | `224, 108, 117` | `P0`, `blocked`, Critical Path |
| `amber` | `#d19a66` | `209, 154, 102` | `P1`, numeric telemetry, subtle warnings |

### Tinted Semantic Surfaces

| Token | Fill | Border | Usage |
| :--- | :--- | :--- | :--- |
| `gate-surface` | `#231d2d` | `#c678dd` | Review Gate (`pending-close`) panel |
| `done-surface` | `#1b2522` | `#98c379` | Verified / `done` panel |
| `done-divider` | `#25362e` | (rule) | Internal rule inside `done` panel |
| `gate-divider` | `#362b47` | (rule) | Internal rule inside Review Gate panel |

---

## 3. Typography & Radii

- **Sans:** `-apple-system, BlinkMacSystemFont, 'Helvetica Neue', sans-serif`
- **Mono:** `ui-monospace, 'SF Mono', Menlo, monospace`
- **Spacing unit:** `8px` (`40px` outer margin, `16px` panel padding)
- **Corner radii:** `8px` outer frame, `6px` panels, `4px` nested rows

---

## 4. Anti-Slop Checklist

- No `<filter>` blur or neon glow effects.
- No decorative gradient fills on backgrounds or text.
- No floating background grid patterns.
- No pill-badge overload on every label.
- Always render SVGs to PNG and inspect the full frame visually before committing.
