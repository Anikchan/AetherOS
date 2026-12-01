# Menu-bar interactions: start menu, dropdowns, tray panels (D6)

- Date: 2026-12-01
- Session: shell session (S-shell, menubar)
- Owner report: *"top left & top right clicks does nothing where I would expect
  options and menus like apple/ubuntu and a start option/spotlight like
  windows/mac to search for available apps."*
- Scope: `shell/` only. No `compositor/**` or `os-build/**` file was touched.

## 1. What was wrong

The menu bar had every visual affordance of a desktop menu bar and no
behaviour behind it:

| Symptom | Cause |
| --- | --- |
| Clicking the logo only toggled a highlight | The logo's `TouchArea` set `open-menu = 0`; nobody consumed that value. `Overlay::Launcher` existed but no click reached it. |
| Clicking `File`/`Edit`/… only toggled a highlight | Same: `open-menu` was a paint-only property. |
| A dropdown *was* drawn in the scene but never appeared on the device | The dropdown was a child of `Menubar`, whose layer surface is exactly 28 px tall. The composed canvas painted it below y=28, but the host only commits the menubar surface's own rectangle, so those rows were dropped. The next surface down is the **background** surface, which is behind app windows and is painted once. |
| The document menu table lied | `File → Open…/Save/Export`, `Edit → Redo/Cut/Find…`, `View → Zoom…`, `Window → Zoom/Move to workspace/Bring all to front` had no handler at all. |
| Tray items did nothing visible | Wi-Fi/Bluetooth toggled a setting silently (no panel, no marker); the clock had **no** `TouchArea` at all. |

## 2. What each click does now

### 2.1 Logo = start menu

`Menubar` → `logo-clicked` → `ShellRoot.start-menu-requested` →
`ShellController::start_menu()`:

- opens `Overlay::Launcher` (the existing 640×420 centred search/launcher panel),
  or closes it when it is already open (toggle);
- the launcher's search field takes the caret on open (`Launcher.init` →
  `SearchField.focus-input()`), so the field is focused, not just drawn;
- typing filters the registry as you go: `c`, `a`, `l`, `c` narrows the list to
  `Calculator` (letters, `space` and `backspace` are routed to the query while
  the launcher is open — see §5 for the limitation);
- `Enter` launches the first (highlighted) result and closes the panel;
- `Esc` closes the panel.

Markers: `AETHER_SHELL_ACTIVATE: surface=menubar item=start-menu` and
`AETHER_SHELL_START_MENU: action=open|close`.

### 2.2 Menu titles = real dropdowns

The menu table moved into the model (`model::menus()`), so the bar, the click
handler, the keyboard and the tests resolve a row to the same action.

| Title | Rows (all enabled unless marked) | Action |
| --- | --- | --- |
| `AetherOS` | About AetherOS, Settings…, —, Lock Screen, Sleep (disabled), Restart… (disabled), Shut Down… (disabled) | Settings / Settings / — / Lock; the three session rows are visibly disabled |
| `File` | New Window, Close Window | re-launch the active app · close the active app |
| `Edit` | Undo, Copy, Paste | app-side requests: the menu closes and the request is logged |
| `View` | Toggle Fullscreen | closes and logs the compositor request |
| `Window` | Minimize, Maximize, Close | geometry rows log; Close closes the active app |

- One dropdown at a time; clicking another title switches menus, clicking the
  open title closes it.
- A click **outside** the panel (anywhere in the menu strip, the bar's empty
  area, the dock, or any panel request) closes it, and so does `Esc`.
- Keyboard while open: `Up`/`Down` move the highlight (wrapping, skipping
  separators and disabled rows), `Enter`/`Space` activate it, `Esc` closes.
  The existing Tab focus ring is untouched (`Tab` still cycles surfaces).
- `MenuItem` gained a `selected` state, so the keyboard highlight is visible
  (`Tokens.accent-soft`).

Every activation logs, in the existing log style:

```
AETHER_SHELL_MENU: menu=<Title> item=<Row> action=<verb>
```

`verb` is one of `settings`, `lock`, `new-window`, `close-window`, `copy`,
`paste`, `undo`, `fullscreen`, `minimize`, `maximize`, `log`. Open/close and the
keyboard highlight use the same prefix:

```
AETHER_SHELL_MENU: menu=<Title> action=open
AETHER_SHELL_MENU: menu=<Title> action=close
AETHER_SHELL_MENU: menu=<Title> item=<Row> action=highlight
```

### 2.3 The dropdown is a surface of its own

The menu bar surface cannot grow (it owns a 28 px exclusive zone and the host's
`write_surface` crops the composed canvas by the plan's negotiated rect), so the
dropdown got a **second layer surface**:

| name | namespace | layer | anchors | size (100 %) | exclusive | keyboard | lifetime |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `menu` | `aether-shell-menu` | Top | top+left, `margin_top` = menu-bar height | 600×240 × text-scale | 0 | none | lazy: mapped only while a menu is open |

- `layers::specs_at()` grows it with the text scale (`600 px × scale`,
  `240 px × scale`), matching the scene (`MenuSurface` is
  `600px * Tokens.text-scale` by `240px * Tokens.text-scale`).
- `wayland::surface_open(name, overlay, menu_open)` decides mapping;
  `panel_open()` is unchanged, and the dropdown is created on first open and
  unmapped when it closes, exactly like the full-screen overlays.
- The panel is drawn **inside** that surface: `Menubar` reports the clicked
  title's `absolute-position.x` (`menu-anchor-x`), the panel is placed there and
  clamped to `root.width - 240px`, so it can never be painted outside the buffer
  that gets committed.
- The strip around the panel is transparent and swallows pointer events, which
  is what makes "click beside the menu to dismiss" work on the device (the
  layer-host scene draws no scrim).

### 2.4 Tray = panels

| Item (callback id) | Opens | Marker |
| --- | --- | --- |
| Wi-Fi (`wifi`) | `Overlay::ControlCenter` | `AETHER_SHELL_TRAY: item=wifi action=open|close` |
| Bluetooth (`bluetooth`) | `Overlay::ControlCenter` | `… item=bluetooth …` |
| Sound (`sound`) | `Overlay::ControlCenter` | `… item=sound …` |
| Battery (`battery`) | `Overlay::ControlCenter` | `… item=battery …` |
| Bell (`notifications`) | `Overlay::Notifications` | `… item=notifications …` |
| Clock (`clock`) | `Overlay::Notifications` | `… item=clock …` |

Each item also logs `AETHER_SHELL_ACTIVATE: surface=tray item=<id>`. Clicking the
same item again closes the panel it opened (`action=close`). The switches
themselves stay in the panel (the Wi-Fi quick tile still toggles and persists
`network.wifi`), which is the behaviour the owner asked for ("options and
menus").

## 3. No dead chrome

Every row that looks clickable now does something, or is visibly disabled:

- **Disabled (dimmed, not selectable by pointer or keyboard):** `Sleep`,
  `Restart…`, `Shut Down…`. The session manager owns those actions and the
  shell has no interface to it yet; they are rendered with `enabled: false`
  instead of pretending.
- **Enabled but log-only (no shell-side effect exists):** `Edit → Undo/Copy/Paste`
  (app-side, the shell has no app IPC), `View → Toggle Fullscreen`,
  `Window → Minimize/Maximize` (compositor-side). Each closes the menu and
  publishes its marker so the request is visible in the journal; they are
  honest requests, not silent no-ops.
- **Real effects:** `About AetherOS`/`Settings…` → Settings, `Lock Screen` →
  lock surface, `New Window` → start the active app again through the same
  spawn seam the dock uses, `Close Window`/`Close` → the app is stopped (dock
  indicator and windows cleared), logo → launcher, all six tray items → panels.

## 4. Tests

`shell/tests/menubar_actions.rs` (new, 1 test, drives `PointerRouter` end to
end on the layer-host scene):

1. Clicks the **logo** at its rendered position → `Overlay::Launcher` +
   `AETHER_SHELL_START_MENU: action=open` + `surface_open("launcher", …)`.
2. Types `c a l c` → query `calc`, `Calculator` in the results, backspace edits
   the query back to empty.
3. `Enter` → the first result launches (`active_app` + a recorded spawn argv).
4. Clicks the **File** title → `menu_title() == Some("File")`,
   `AETHER_SHELL_MENU: menu=File action=open`, `ui.get_menu_open() == 1`,
   `menu_open_surface("menu", true)` and `panel_open("menu", …) == false`.
5. Asserts the **`New Window` row is inside the `menu` surface rectangle**
   (the device bug was a dropdown outside the committed surface) and that the
   panel follows the title (`row_x > 44`).
6. Reads the composed canvas: the row's pixels are opaque (`alpha > 200`), the
   strip beside the panel is fully transparent (`alpha == 0`).
7. Keyboard: `Down` moves the highlight (and `ui.get_menu_selected()` follows),
   `Up` returns, `Esc` closes with `action=close`.
8. Clicks `File → New Window` → `item=New Window action=new-window`, menu
   closed, a second spawn request recorded.
9. Clicks `Edit → Copy` → `item=Copy action=copy`, menu closed.
10. Clicks `View → Toggle Fullscreen` → `item=Toggle Fullscreen action=fullscreen`.
11. Clicks `Window → Close` → `item=Close action=close-window` and the app is no
    longer running.
12. Clicks the transparent strip beside the panel → menu closes (`action=close`).
13. Tray: `Sound` opens/closes the control centre with `action=open|close`;
    `Wi-Fi on`, `Battery 84%` and `Bluetooth on` open it too (each with its
    marker); the `Clock <HH:MM>` item opens and closes the notification centre.
14. Asserts the disabled session rows are disabled and every enabled row
    resolves to a non-empty action verb, and that `Tab` still draws the ring.

Supporting unit tests:

- `model::tests::the_menu_table_matches_the_required_actions`
- `model::tests::menus_toggle_close_and_skip_the_disabled_rows`
- `model::tests::typing_filters_only_while_the_launcher_is_open`
- `layers::tests::the_menu_dropdown_has_its_own_surface_below_the_bar`
- `wayland::tests::the_menu_surface_follows_the_open_menu`

Updated for the new behaviour:

- `shell/tests/interaction.rs`: a tray click now opens the control centre (the
  tray no longer flips Wi-Fi silently); the advertised row set changed.
- `shell/tests/compositor_handshake.rs`: the plan is 10 surfaces now (six chrome
  + the lazy dropdown + three lazy full-screen overlays), and the boot journal
  must **not** contain `aether-shell-menu`.

## 5. Gates (this session, on the macOS dev host)

```
$ LIBRARY_PATH=/opt/homebrew/lib cargo build -p aether-shell
    Finished `dev` profile … (no warnings from the crate)

$ LIBRARY_PATH=/opt/homebrew/lib cargo test -p aether-shell
    167 lib tests ok, every integration suite ok
    compositor_handshake 7 ok (against the real headless compositor)
    menubar_actions 1 ok
    interaction 1 ok
    pointer_click 1 ok
```

Pixel/geometry evidence from the test run (1920×1080, text scale 100 %):
`menu` surface rect `(0, 28, 600, 240)`; the `File → New Window` row centre fell
inside it. At 200 % text scale the titles end at x ≈ 421 and the surface is
1200×480, so the 240 px panel stays inside.

A pre-existing failure was found and fixed while getting the suite green:
`freezer::adopt("")` parsed `1` out of `adopt  1` and returned "no freezer
daemon" instead of "invalid app id"; `adopt`/`activate` now validate the id
before building the request line (no behaviour change for valid ids).

## 6. What still needs the device

1. Flash the image and click: logo → launcher with a caret in the search field;
   a menu title → dropdown under it; a row → the journal line; the tray → panel.
2. Device acceptance greps:

```sh
# The dropdown surface exists only while a menu is open.
journalctl -b -u aether-shell | grep -c 'AETHER_COMPOSITOR_LAYER_SURFACE: namespace=aether-shell-menu'
# Expected: 0 on a session where nobody opened a menu.

# After clicking the logo, then File, then a tray item:
journalctl -b -u aether-shell | grep -E 'AETHER_SHELL_(START_MENU|MENU|TRAY)'
# Expected, in order:
#   AETHER_SHELL_ACTIVATE: surface=menubar item=start-menu
#   AETHER_SHELL_START_MENU: action=open
#   AETHER_SHELL_MENU: menu=File action=open
#   AETHER_SHELL_MENU: menu=File item=New Window action=new-window
#   AETHER_SHELL_TRAY: item=sound action=open

# The host knows the surface, even before it is mapped.
aether-shell --host-plan | grep aether-shell-menu
# Expected: a LAYER_PLANNED line with name=menu layer=Top lazy=true

# A compositor journal must show the dropdown only after it is opened, on Top:
journalctl -b | grep 'AETHER_COMPOSITOR_LAYER_SURFACE: namespace=aether-shell-menu'
# Expected: namespace=aether-shell-menu layer=Top … once a menu has been opened.
```

3. Still device-side, not verifiable headless:
   - the dropdown lands under the clicked title at 1.5×/2× output scale
     (the test only proves the geometry at 100 %);
   - `Edit`/`View`/`Window` rows reach an app or the compositor (they are
     log-only here; wiring them to the app IPC / WM protocol is a follow-up);
   - typing digits/punctuation into the launcher search (the keymap table only
     owns letters, `space`, `backspace`; digits and punctuation need their own
     keymap entries before they can be forwarded).
