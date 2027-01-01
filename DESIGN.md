# pocket-ledger — Design System

> Frosted glass over a neutral backdrop. White, grey and black do the work; one iOS blue says "here". Serious about numbers, easy on the eyes.

Built from the `apple` reference in the awesome-design-md library (single blue accent, near-black ink, pill actions, 600-weight headings, tight tracking, frosted bars), adapted to a **desktop app that feels like a tablet app**. Two more references shape the layout: `revolut` (pill tabs, large touch targets) and `coinbase` (list rows led by a round plate). Deviations from that reference are marked **[adapted]**. It replaces the earlier warm-paper system; the HTML in `design/mocks/` still shows that older look and is kept only as a layout reference.

## 1. Principles

1. **Glass needs something behind it.** Two large neutral orbs sit fixed behind the app. Panels blur them; gaps show them sharp.
2. **One accent.** Blue marks the primary action, the current selection, focus and the key chart line. Nothing else in the chrome is coloured.
3. **Numbers first.** Tabular figures, right alignment, explicit sign. Colour is a second cue, never the only one.
4. **Legible before translucent.** Contrast is measured on glass over the worst part of the backdrop, not on white.
5. **Quiet motion.** 120–150 ms state changes; buttons press to `scale(0.96)`; sheets and toasts rise into place. No decorative animation.
6. **Touch first.** One centred column, cards and lists instead of side-by-side panels and tables. Detail opens in a sheet on top, never beside the list.

## 2. Colour

Values live in `src/styles/tokens.css`, each declared once with `light-dark()`. The theme follows the OS; `data-theme="light|dark"` on `<html>` forces one (no setting exposes it yet).

| Token | Use |
|---|---|
| `--bg*`, `--orb-*` | Backdrop gradient and orbs. Neutral only |
| `--surface` | Glass panels: cards, month selector. Pair with `backdrop-filter: var(--glass-blur)` |
| `--surface-overlay` | Dialogs, nearly opaque. The scrim does the blurring |
| `--surface-bar` | Floating tab bar |
| `--surface-solid` | Opaque fallback, native option lists, focus-ring gap |
| `--field` | Inputs, selects, secondary buttons (translucent, no blur of their own) |
| `--surface-sunken` / `--surface-selected` | Hover, headers, tracks / blue-tinted selection |
| `--text`, `--text-body`, `--text-muted` | Text. `--text-muted` only on glass, never on the bare backdrop |
| `--accent` | iOS blue `#007aff` / `#0a84ff`. **Graphics only**: bars, rings, lines |
| `--accent-fill` | `#0071e3`, under white text (4.7:1). iOS blue with white is only 4.0:1 |
| `--accent-text` | Blue text and icons on glass |
| `--positive`, `--negative`, `--warning` | Money and status only **[adapted]** |
| `--badge-neutral`, `--badge-strong`, `--badge-accent` | Tag fills |

**Categories [adapted].** `--cat-1…8` are iOS-like hues (orange, red, violet, green, graphite, yellow, turquoise, pink) plus grey. Blue is left out so a category never reads as a selected item. They only fill dots and bars next to a label, or tint a plate. Stored tokens (`cat-1`…) keep their hue family from the earlier palette.

**Charts.** Income `--cat-4`, expense `--text`, balance line `--accent`. Every chart ships a visually hidden data table.

## 3. Typography

- **Inter Variable**, latin subset, bundled from `@fontsource-variable/inter` (SF Pro is not licensed for Windows). No remote fonts.
- Weights: 400 body · 500 labels, buttons · 600 headings, key figures. Never 700 or above.

| Role | Size | Weight | Tracking |
|---|---|---|---|
| Hero figure | 48px (40px narrow) | 600 | -1.4px |
| Page title | 32px | 600 | -0.6px |
| Card figure | 26–34px | 600 | -0.6 to -0.8px |
| KPI value | 20px (16px narrow) | 600 | -0.31px |
| Card title | 17px | 600 | -0.3px |
| Body, row title | 15px | 400 / 500 | -0.14px |
| Row second line | 13px | 400 | -0.14px |
| Caption, table header | 12px | 500 | 0, sentence case |

## 4. Number, date and text formatting (es-ES)

- Amounts: `1.234,56 €`, always grouped (`useGrouping: 'always'`). True minus sign `−` (U+2212); explicit `+` for income in lists.
- Dates: `hoy`, `ayer` or `jueves, 28 de enero` as day headings in lists; `dd/MM/yyyy` in details; `15 nov 2026` in headers; `noviembre 2026` in month pickers.
- Percentages: `23,4 %`, with the space. All strings via `core/strings.ts`.

## 5. Shape, spacing, elevation

- **Radius:** 24px cards, dialogs and sheets · 12px inputs, banners · pill for buttons, search, tabs, segmented control, tags.
- **Spacing:** 4, 8, 12, 16, 20, 24, 32. Controls 44px, card padding 20px, section gap 20px.
- **Elevation:** `--shadow-card` (1px top highlight plus one wide soft shadow), `--shadow-control`, `--shadow-button`, `--shadow-popover`.

## 6. Layout

- Title bar (`shell/title-bar.ts`), 44px, full width, replaces the native one: logo (24px) on the left, window controls on the right, the rest drags the window. It has no fill, line or title: only a blur that fades out at its bottom edge. Content scrolls under it; offset anything sticky or full height by `--titlebar-h`.
- One centred column, up to 960px wide. The window opens at 1024×800 and shrinks to 420px; below 640px grids collapse to one column.
- **Tab bar:** floating glass pill, centred at the bottom, five tabs with icon and label: Resumen, Movimientos, Presupuestos, Cuentas, Ajustes. Content scrolls under it; the page reserves `--tabbar-space`.
- **Sub-tabs:** segmented pill at the top of sections with several screens (Movimientos: Lista, Categorías, Reglas; Cuentas: Banco, Importar). They stand in for the page title, which stays for screen readers only.
- Page order: title and actions, month selector (centred), hero card with the key figure, then cards and lists.

## 7. Components

- **Primary button:** `--accent-fill`, white text, pill. One per view region.
- **Secondary button:** `--field` with `--border-strong`. **Icon button:** 44×44, transparent. Small buttons inside a row: 36px high.
- **Window controls:** grey 26px discs inside full-height targets (36px wide, 44px for close) that reach the window corner. Close turns `--window-close` on hover. Dimmed while the window is inactive. Out of the Tab order, like native ones (Alt+F4, Win+arrows).
- **Banner:** set `--tone` (`--accent`, `--positive`, `--negative`); fill and border derive from it.
- **Segmented control:** grey track, raised thumb.
- **Touch list** (`.list`, `.row`): round plate (`.plate`, 44px, category tint with an initial or icon), title with badges, muted second line, figure on the right. Rules start after the plate. A list that opens something stays a real `<table>` with a visually hidden header, arrow keys to move and Enter to open.
- **Sheet** (`<app-modal sheet>`): detail and edit forms. Centred dialog; slides up from the bottom edge below 640px. Backdrop and Escape close it only when there are no unsaved edits; the close and discard buttons always work.
- **Toast** (`.status-line`): result of an action, floating above the tab bar. Fades after 6 s, errors after 14 s.
- **Table:** only for raw file data (import mapping), inside a horizontal scroller.
- **Budget card:** amount left as the main figure, then the bar, then spent and percentage.
- **Budget bar:** `--accent`; `--warning` near the limit; `--negative` with a label when over.
- **Empty state:** one line of text and one secondary action.

## 8. Accessibility

- Text ≥ 4.5:1 and graphics ≥ 3:1, measured on glass over the darkest (light theme) or lightest (dark theme) orb tone.
- Visible focus ring everywhere; full keyboard navigation; hit targets 44×44, and never under 36px high.
- `prefers-reduced-transparency` (Windows "Transparency effects" off) makes panels opaque and hides the orbs.
- `prefers-reduced-motion` removes transitions.

## 9. Pitfalls

- `backdrop-filter` makes an element the containing block for `position: fixed` children. Never put `<app-modal>` inside a `.card`.
- Clip cards with `overflow: clip`, not `hidden`, or focus rings and sticky children get cut off.
- No blur inside blur: a nested `backdrop-filter` only sees its parent panel, costs GPU time and adds nothing.
- No second accent colour, no coloured backdrop, no remote fonts, images or scripts (CSP, local-first).

## 10. App icon

A piggy bank seen from the front, with a euro coin dropping into the slot. Symmetrical and centred. The head and ears are translucent glass over a light aqua tile (`#74e6ea` to `#16a9c9`); details are `#0a7c94`. The coin is flat white with a rounded grey euro sign (`#7f98a3`), with equal margins on all four sides. The artwork keeps the same distance to the top and bottom of the tile. The aqua belongs to the icon only: the interface accent stays iOS blue.

- `assets/icon-source.svg` is the master. `assets/icon-source-small.svg` is a simplified drawing (plain coin, larger features, less transparency), used up to 32 px.
- After changing either, run `node scripts/build-icons.mjs`. It writes `src-tauri/icons`, `public/favicon.ico` and `public/logo.svg` (title bar).
