# Design system

## 🔒 LOCKED: the owner's three-screen home (do not change without the owner's explicit OK)
The home screen is **three screens side by side**, each with its own UI and interface.
The owner's brief, kept word for word:

1. **Left — Full-Bleed Cinematic Console UI (PS5 / Media-First Style):** "Built like a high-end
   machine rather than an office spreadsheet computer—full-screen atmospheric artwork,
   whisper-quiet top status info, bold card rows, and zero cluttered file trees or tiny buttons."
2. **Center (default home) — Detached-Chrome Spatial UI (visionOS Style):** "Instead of trapping
   every app inside a heavy window frame with cramped toolbars and sidebars, navigation bars and
   controls detach into clean, floating pills orbiting the main content with physical depth and lighting."
3. **Right — Medieval history + Elden Ring / The Witcher 3 / RDR2 UI:** art and interface built
   around medieval history and those games' look (owner's reference images), with original assets.

Rules that follow from the lock:
- All three screens always exist; none is merged, dropped, or restyled into another.
- Each keeps its own layout paradigm, not just a colour theme.
- Apps are written once and rendered by all three (see ARCHITECTURE.md §5), so every app works in every screen.
- Boot and crash screens are not part of the home; they may use the Keep palette.

### Visual acceptance

The owner's highest UI priority is an exact visual match to these original 1600×1000 captures
from commit `ff61cfcd5138f306a88006ebdc88a293c49b8c91` (confirmed 2026-12-18).

| Left | Center (default) | Right |
|---|---|---|
| [Theatre](screenshots/design-lab-0-theatre.png) | [Aether](screenshots/design-lab-1-aether.png) | [The Keep](screenshots/design-lab-2-keep.png) |

The images take precedence over conflicting written values or later prototype changes.
Use `design-lab/index.html?realm=0|1|2` to inspect the artwork, layout and interactions.
Never replace a reference to make a comparison pass.
Use the [visual checks](../tools/visual/README.md) to reproduce the browser frames and
compare the OS captures separately.

1. Capture each working home screen in QEMU at 1600×1000. Reproduce the reference content,
   selection, time and animation state so the comparison is repeatable.
2. Compare each capture pixel by pixel with its original at native size. Inspect the difference
   image for changes in artwork, crop, typography, spacing, icons, colors, lighting, shadows,
   transparency and fine details. Fix differences and repeat. Any unresolved difference
   blocks acceptance unless the owner explicitly approves it.
3. At other resolutions, preserve the composition and proportions. Check for stretching,
   clipping and missing details. Performance work must preserve the approved appearance.
4. Show the owner the originals alongside the OS captures and difference images.
   Get approval for all three before marking the visual work complete.

Open the [Phase 6 comparison](phase6-review.html) locally for the three native
captures, originals, difference overlays and the shared file browser. The owner
approved all three home screens on 2026-12-19. The original images remain the standard.

## The three realms
Home is three side-by-side realms. Switch with `Q`/`E`, swipe, or LB/RB.

### Left — THEATRE (cinematic console)
Full-bleed atmospheric artwork of the focused item, a whisper-quiet status line at the top,
bold card rows at the bottom, button-prompt footer. No file trees, no tiny buttons. Gamepad-first.

### Center — AETHER (spatial)
Content floats as smoked-glass panels with depth and soft light. Navigation and controls are
**detached pills** orbiting the content (tab rail on the left, toolbar below), never a heavy frame.
Mouse/keyboard-first.

### Right — THE KEEP (medieval dark fantasy)
Owner's references: medieval history, Elden Ring, The Witcher 3, RDR2. Ingredients:
- **Ink-brush black panels** with rough torn edges; ivory **engraved/woodcut-style** icons
- **Tarnished-gold hairline frames** with small ornamental corners and diamond dividers
- **Illustrated parchment maps** — the file manager is a world map (drives = regions, folders = landmarks)
- **Radial wheel** (hold) for quick actions; **inventory grid** for apps ("Satchel")
- **Skill-tree** layout for Settings; **wax-seal** notifications; one original **sigil** per app
- Footer button prompts like a game pause menu; monochrome pause backdrop

All art is original. The game images in the brief are mood references only.

## Tokens (shared; realms override)
| Token | Hex | Use |
|---|---|---|
| canvas-void | `#070709` | base background |
| smoked-glass | `#0C0B0E` @ 80% | floating panels |
| tarnished-gold | `#C8A96E` | focus, active frames, hairlines |
| dim-gold | `#6E5B3A` | inactive frames and rules |
| wax-crimson | `#8F1D21` | alerts, close, selection (Keep) |
| parchment-ivory | `#E6DEC8` | primary text, icons |
| ash-grey | `#8A8478` | metadata, hints |
| parchment | `#D9C9A3` | map/paper surfaces |
| ink | `#0E0D0C` | ink-brush panels |

## Type
| Role | Font | License |
|---|---|---|
| Display / headers | Cinzel | OFL |
| Body | EB Garamond | OFL |
| Telemetry / logs | JetBrains Mono | OFL |
| Theatre / Aether UI | Inter (proposal) | OFL |

## Spacing & shape
4-pt grid (4, 8, 12, 16, 24, 32, 48, 64). Aether radius 28 (panels) / 999 (pills).
Keep radius 0–2 with ornamented corners. Theatre cards radius 12.

## Motion
Realm switch 420 ms ease-out slide + parallax backdrop. Focus 120 ms. Radial wheel opens 160 ms.

## Status
The appearance in the three reference images is locked. Use the values above as implementation
guidance and correct them wherever necessary to match the images.
