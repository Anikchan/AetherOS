# D6 — Shell keymap: the configured XKB layout, not a built-in `us` table

- Date: 2026-11-29
- Session: `shell` (territory `shell/**`, this file)
- Crate: `aether-shell`
- Status: **implemented and verified on the macOS dev host** (218 tests green
  for `aether-shell` + `aether-ui`, `cargo check --workspace` clean). The
  on-device checks in §6 need the Dell and the image file in §7.

## 1. The gap

`shell/src/keys.rs` carried a hand-written `us` table: evdev keycode → keysym →
binding name. On the Dell that meant

- every non-US layout produced the wrong keysym (German `z`/`y`, AZERTY
  `a`/`q`/`z`/`w`, digits on `fr`), so `Super+<letter>` shortcuts fired on the
  wrong physical key or not at all;
- the table was a second, divergent source of truth next to the compositor's
  keymap (the compositor compiles the real one with libxkbcommon);
- changing the layout meant editing Rust.

## 2. The fix

### 2.1 Where the layout comes from (`shell/src/keys.rs`)

| Precedence | Source | Marker `source=` |
| --- | --- | --- |
| 1 | `--keymap <layout> [variant]` (acceptance harness) | `flag` |
| 2 | `AETHER_SHELL_KEYMAP="<layout> [variant]"` | `env` |
| 3 | `XKBLAYOUT` / `XKBVARIANT` in `/etc/default/keyboard` | `file` |
| 4 | built-in default `us` | `default` |

- `request_from(env, file)` is a pure function (precedence, quoting,
  `XKBLAYOUT="us,de"` keeps the first group) and is unit tested.
- The value is read once per process: `keys::keymap()` (`OnceLock<Keymap>`), and
  `keys::init_keymap()` is called at the very top of `--connect` and
  `--interactive`, before any `AETHER_SHELL_KEY` can appear.
- Exactly one resolved line is logged:

  ```text
  AETHER_SHELL_KEYMAP: layout=de variant=none source=env
  ```

  A requested variant is printed verbatim; an empty one prints `none` so the
  line stays `key=value` parseable.

### 2.2 Real parser, real keysyms

The table is now **compiled by libxkbcommon** (`xkbcommon = "0.8"`, the binding
the workspace already gets through smithay; only the binding is added to
`aether-shell`), with the same RMLVO the compositor uses (`rules=evdev`,
`model=pc105`):

```rust
xkb::Keymap::new_from_names(&ctx, "evdev", "pc105", layout, variant, None, 0)
```

For every keycode in the compiled keymap the shell keeps an entry when the level-0
keysym is one it understands (letters `a`-`z`, `Escape`, `Tab`/`ISO_Left_Tab`,
`Return`/`KP_Enter`, `space`, the four arrows). Level 0 and level 1 become
`keysym` and `shift_keysym`, so Shift now comes from the layout's own symbol
tables (Shift+Tab = `ISO_Left_Tab`, Shift+letter = the capital the layout
defines) instead of a hard-coded `- 0x20`.

The binding name follows the **keysym**, not the physical position — the XCU
rule — so on `de` the key labelled Y binds `z` and on `fr` the key labelled A
binds `q`. `Super+<letter>` therefore means what the user reads on the keycap.

The wire contract is untouched:

- `wl_keyboard.key.key` stays the evdev code, and a keymap is indexed with
  `xkb = evdev + 8` (`XKB_KEYCODE_OFFSET`, `xkb_keycode()`), asserted on every
  owned key (`the_offset_rule_is_evdev_plus_eight`).
- `AETHER_SHELL_KEY: evdev=… keysym=0x… binding=… handled=… focus=… ring=…` keeps
  its exact shape; only the values now follow the configured layout.

### 2.3 Fallbacks

| Situation | Marker | Effective keymap |
| --- | --- | --- |
| layout does not exist / no symbols file | `AETHER_SHELL_KEYMAP_WARNING: layout=<l> variant=<v> source=<s> fallback=us reason=compile-failed` | parsed `us` (`source=default`) |
| no `xkeyboard-config` at all, `us` cannot compile | `AETHER_SHELL_KEYMAP_WARNING: layout=us fallback=builtin reason=xkb-data-unavailable` | built-in `us` table |
| `--keymap` given twice | first resolution wins, nothing is re-logged | — |

The built-in `us` table survives only as the last-resort fallback; a test
(`the_builtin_table_matches_the_parsed_us_keymap`) pins it to the parsed `us`
keymap key for key, so the two cannot drift.

### 2.4 CLI

```text
aether-shell --keymap <layout> [variant]   # anywhere on the command line
aether-shell --keymap-check                # resolved marker + one row per owned key
```

`--keymap` is extracted before dispatch, so `aether-shell --keymap de --connect …`
and `aether-shell --connect … --keymap de` both work. `--keymap-check` prints the
same table `dispatch` uses, without a compositor — that is how the layout table
below was produced.

## 3. Layout table (evidence)

`./target/debug/aether-shell --keymap <layout> --keymap-check` on the dev host
(libxkbcommon 1.13.2, `xkeyboard-config` 2.4x):

| evdev | xkb | us keysym / name | de keysym / name | fr keysym / name |
| --- | --- | --- | --- | --- |
| 1 | 9 | `0xff1b` escape | `0xff1b` escape | `0xff1b` escape |
| 15 | 23 | `0xff09` tab (shift `0xfe20`) | `0xff09` tab (shift `0xfe20`) | `0xff09` tab (shift `0xfe20`) |
| 16 | 24 | `0x0071` q | `0x0071` q | `0x0061` **a** |
| 21 | 29 | `0x0079` y | `0x007a` **z** | `0x0079` y |
| 28 | 36 | `0xff0d` enter | `0xff0d` enter | `0xff0d` enter |
| 30 | 38 | `0x0061` a | `0x0061` a | `0x0071` **q** |
| 44 | 52 | `0x007a` z | `0x0079` **y** | `0x0077` **w** |
| 57 | 65 | `0x0020` space | `0x0020` space | `0x0020` space |
| 96 | 104 | `0xff8d` enter (KP) | `0xff8d` enter (KP) | `0xff8d` enter (KP) |
| 103/105/106/108 | 111/113/114/116 | up/left/right/down | up/left/right/down | up/left/right/down |

`de` and `fr` resolve from the same `/usr/share/X11/xkb` (Homebrew prefix on
macOS) the image ships; `de` keeps `q` at evdev 16 — the requested check — and
swaps `y`/`z`, which is what proves the table is layout-driven rather than the
old constant.

Fallback evidence (`--keymap nonsense`):

```text
AETHER_SHELL_KEYMAP_WARNING: layout=nonsense variant=none source=flag fallback=us reason=compile-failed
AETHER_SHELL_KEYMAP: layout=us variant=none source=default
```

## 4. Files changed

| File | Change |
| --- | --- |
| `shell/src/keys.rs` | `Keymap`/`KeyEntry`/`KeymapSource`, `request_from`, `resolve`, `override_keymap`, `keymap()`, `init_keymap`, `dispatch_with`; the `us` table is now the fallback only |
| `shell/src/main.rs` | `--keymap` extraction + `--keymap-check`; `init_keymap()` at the top of `--connect`/`--interactive`; usage text |
| `shell/Cargo.toml` | `xkbcommon = "0.8"` (binding only; libxkbcommon + `xkeyboard-config` come from the host/image) |
| `shell/build.rs` | macOS: pass the Homebrew library path to the linker (Linux finds `/usr/lib/libxkbcommon.so` unaided) |
| `shell/tests/keymap.rs` | new: `us` baseline vs `fr` through a real `ShellController` (Super+a is the Q-position key on AZERTY) |
| `docs/2026/11/29/results/shell-keymap.md` | this file |

## 5. Tests

```text
cargo test -p aether-shell -p aether-ui        → 218 passed; 0 failed
cargo check --workspace                        → clean
```

New/updated in `shell/src/keys.rs`:

| Test | What it pins |
| --- | --- |
| `the_offset_rule_is_evdev_plus_eight` | `xkb = evdev + 8` for every owned key (not `+ 7`, not `+ 9`) |
| `the_de_layout_produces_the_keysym_the_user_typed` | `de` Super+q → `0x71`, `de` swaps `y`/`z`, `us` does not |
| `the_fr_layout_moves_the_letters_to_the_azerty_rows` | `fr` KEY_Q → `a`, KEY_A → `q`, KEY_Z → `w`; non-alpha keys unchanged |
| `an_invalid_layout_falls_back_to_us_with_a_warning` | fallback layout, `source=default` and the `AETHER_SHELL_KEYMAP_WARNING … fallback=us` marker |
| `the_layout_request_prefers_the_environment_then_the_image_file` | flag/env/file/default precedence, quoting, `XKBLAYOUT="us,de"` |
| `the_builtin_table_matches_the_parsed_us_keymap` | fallback table == parsed `us` |
| `keysyms_follow_the_us_layout`, `bindings_are_unique_and_stable`, `injected_evdev_codes_map_to_the_expected_keysyms` | `us` baseline unchanged (`tab`/`enter`/`escape`/`space`/Shift+A) |

New in `shell/tests/keymap.rs`: `super_shortcuts_follow_the_configured_layout`
drives `dispatch_with(&Keymap, …)` through a real `ShellController`: `us`
KEY_Q + Super is unbound, the `fr` Q-position key + Super produces `super+a`,
opens the Overview and logs `keysym=0x0061 binding=super+a`, and plain `fr`
typing never reaches the shell.

Both layout-dependent tests skip with a printed line on a host without
`xkeyboard-config` (the repo's host-gated convention); the `us` tests never skip.

## 6. Device check (Dell) — to run

```sh
# 1. What the image says the layout is
cat /etc/default/keyboard                    # expect XKBLAYOUT="…"

# 2. What the shell resolved (one line, before any key)
journalctl -u aether-shell | grep AETHER_SHELL_KEYMAP
#    expect: AETHER_SHELL_KEYMAP: layout=<same as the file> variant=… source=file
#    (layout=us … source=default when the image has no keyboard file, §7)

# 3. The table the shell will use
aether-shell --keymap de --keymap-check | head -5

# 4. Press Super+q on a `de` layout, then read the marker
journalctl -u aether-shell -f | grep AETHER_SHELL_KEY
#    expect: AETHER_SHELL_KEY: evdev=16 keysym=0x0071 binding=super+q handled=…
```

Acceptance: the `AETHER_SHELL_KEYMAP` line names the layout in
`/etc/default/keyboard` (or the `--keymap` override), and `Super+q` produces
`keysym=0x0071` with `binding=super+q` on `de`.

## 7. Request for the image session (not changed here)

`os-build/**` is the image session's territory. `xkeyboard-config` is already in
the defconfig (the comment at `os-build/buildroot/aetheros_defconfig:183` says
so), but **nothing writes `/etc/default/keyboard`**: the requested file and lines
are

```sh
# os-build: create at image build time (post-build or a rootfs overlay)
/etc/default/keyboard
XKBMODEL="pc105"
XKBLAYOUT="us"          # the installer/locale step should overwrite this
XKBVARIANT=""
XKBOPTIONS=""
```

Without it the shell falls back to `us` (`source=default`) — correct for a US
keyboard, wrong for any other. The installer should write the user's choice to the
same file, which is what `dpkg-reconfigure keyboard-configuration` does.

## 8. Risks

- **libxkbcommon at link time.** The shell now links the system library. CI
  installs `libxkbcommon-dev`; the image ships it; the macOS dev host needs
  `brew install libxkbcommon` (present here) and `shell/build.rs` adds the
  Homebrew search path. `cargo check` needs none of it.
- **One layout group.** The shell compiles layout group 0 only, so a
  multi-layout session (`XKBLAYOUT="us,de"`) binds the first group. Layout
  switching needs the compositor's group index on `wl_keyboard.modifiers`, which
  is a separate change.
- **Non-Latin layouts.** Binding names derive from ASCII letters, so a `ru`/`gr`
  session has no `Super+<letter>` shortcuts (the keysym is not a Latin letter).
  The previous table gave positional shortcuts there but with the wrong keysyms;
  a fallback to the group's Latin symbol is the follow-up if that ships.
- Device verification (§6) still pending on the Dell.
