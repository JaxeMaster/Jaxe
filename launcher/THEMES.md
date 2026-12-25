# Your own themes

A theme changes how the launcher looks: colours, background, corners, fonts, layout, motion, and with CSS everything
else. It is one JSON file that you can keep, change and give to others. The seven built-in themes stay as they are; your
theme starts from one of them and says only what is different.

The built-in themes have two looks, which you choose under *Theme* on *System*: **Redline**, and **Legacy**, the one the
launcher had before. Your own theme has the look its file names in `shape.look`, and Legacy without one, so it looks the
same for everybody you give it to. *New theme* takes the one you picked.

## Make one

1. Open *System* and choose *New theme* under *Theme*. You see every change at once.
2. Or write the file yourself: put it into `%LOCALAPPDATA%\jaxe\themes` (the folder button beside *Import* opens it) and
   choose it under *Theme*. When you save the file, the window follows. Links and folders in there are left out.

```json
{
  "$schema": "https://raw.githubusercontent.com/JaxeMaster/Jaxe/main/launcher/schema/theme.schema.json",
  "name": "Harbour",
  "base": "Midnight",
  "colors": { "accent": "#28d7fe" },
  "shape": { "cardRadius": 18 },
  "layout": { "sidebar": "right" }
}
```

Only `name` is needed. `base` is `Purple`, `Red`, `Midnight`, `Santos`, `Gold`, `Synth` or `Slate`. The game's F1 and F10
menus take their colours from it too, apart from an `accent` or a `bg` that your theme sets as `#rgb` or `#rrggbb`. With
the `$schema` line, editors such as Visual Studio Code suggest names and mark mistakes. Comments and commas at the end of
a list are fine. A value that does not fit is left out, the rest still counts.

Three examples to start from are in [`themes/`](themes): [Paper](themes/paper.json) changes only colours,
[Evening Sky](themes/evening.json) has a gradient, an image and another layout, and [Phosphor](themes/phosphor.json) uses
`css`. *Import* takes them.

**Keep it readable.** Text needs a contrast of at least 4.5 to 1 with what is behind it. That goes for `text`, `muted` and
`faint` on `bg`, `side`, `surface` and `surface2`, for `accentFg` on `accent`, and for all of them on your image. When a
picture is too lively, lower `imageOpacity` or raise `imageBlur`.

## What a theme can set

- **Colour**: `#rgb`, `#rrggbb`, or `#rrggbbaa` with the last two digits for how solid it is.
- **Font names**: one or more with commas between them, such as `"Bahnschrift, Verdana"`. The first one that is installed
  counts; the launcher's own fonts follow by themselves.
- **Gradient**: one or more CSS gradients with commas between them, such as `"linear-gradient(160deg, #101a33, #2a1840)"`.
- **Image**: the picture itself as a `data:` URL (PNG, JPEG, WebP or GIF, up to 8 MB). Choosing one in the launcher does
  this for you. An address or a path does not work, so a theme is always complete and loads nothing.

"Follows other colours" means that the value fits itself to the rest until you set it. The tables have what counts in the
Legacy look; what Redline has instead is in [`schema/looks.json`](schema/looks.json). The last column has the CSS
variable or the attribute of `<html>` for use in `css`, and for the image what draws it.

<!-- made by tools/themes.mjs: begin -->

### `colors`

| Name | What | Values | Without it | In `css` |
|---|---|---|---|---|
| `bg` | Page and dialogs | colour | the base theme's | `--bg` |
| `side` | Sidebar | colour | the base theme's | `--side` |
| `surface` | Cards and search box | colour | the base theme's | `--surface` |
| `surface2` | Buttons, lists and text boxes | colour | the base theme's | `--surface2` |
| `surface3` | Buttons under the pointer, slider tracks | colour | the base theme's | `--surface3` |
| `line` | Lines inside cards | colour | the base theme's | `--line` |
| `line2` | Borders of open lists, messages and dialogs | colour | the base theme's | `--line2` |
| `text` | Text | colour | the base theme's | `--text` |
| `muted` | Quieter text | colour | the base theme's | `--muted` |
| `faint` | Quietest text | colour | the base theme's | `--faint` |
| `accent` | Accent | colour | the base theme's | `--accent` |
| `accent2` | Second accent, in the logo | colour | the base theme's | `--accent2` |
| `accentFg` | Text on the accent | colour | the base theme's | `--accentfg` |
| `accentHover` | Accent buttons under the pointer | colour | follows other colours | `--accent-hover` |
| `solid` | Filled buttons, switches and picks | colour | follows other colours | `--solid` |
| `solidHover` | Filled buttons under the pointer | colour | follows other colours | `--solid-hover` |
| `solidText` | Text on filled buttons | colour | follows other colours | `--solidfg` |
| `accentSoft` | Soft accent behind marks and picks | colour | follows other colours | `--accent-soft` |
| `hover` | Rows under the pointer | colour | follows other colours | `--hover` |
| `good` | Good | colour | `#5cc08a` | `--good` |
| `warn` | Warning | colour | `#e3b341` | `--warn` |
| `bad` | Problem | colour | `#e5646a` | `--bad` |
| `goodSoft` | Behind good marks | colour | follows other colours | `--good-soft` |
| `warnSoft` | Behind warnings | colour | follows other colours | `--warn-soft` |
| `badSoft` | Behind problems | colour | follows other colours | `--bad-soft` |
| `titleBar` | Title bar | colour | none | `--titlebar` |
| `dockColor` | Bar with the Play button | colour | follows other colours | `--dock` |
| `dialog` | Dialogs | colour | follows other colours | `--dialog` |
| `veil` | Over the window behind a dialog | colour | `#0000007f` | `--veil` |
| `cardLine` | Borders of cards | colour | none | `--card-line` |
| `controlLine` | Borders of buttons, lists and text boxes | colour | none | `--control-line` |
| `focus` | Keyboard focus | colour | follows other colours | `--focus` |
| `scrollbar` | Scroll bars | colour | follows other colours | `--scrollbar` |
| `closeButton` | Close button under the pointer | colour | `#e81123` | `--close` |
| `closeIcon` | Cross of the close button under the pointer | colour | `#ffffff` | `--closefg` |

### `background`

| Name | What | Values | Without it | In `css` |
|---|---|---|---|---|
| `gradient` | Gradient | gradient | none | `--gradient` |
| `image` | Image | image | none | `body::after` |
| `imageOpacity` | Strength of the image | 0 to 1 | 0.35 | `--image-opacity` |
| `imageBlur` | Blur of the image | 0 to 60 px | 0 px | `--image-blur` |
| `imageFit` | Size of the image | `cover`, `contain`, `stretch`, `tile` | `cover` | `data-image-fit` |
| `imageX` | Image position across | 0 to 100 % | 50 % | `--image-x` |
| `imageY` | Image position down | 0 to 100 % | 50 % | `--image-y` |
| `titleBarOpacity` | Strength of the title bar's colour | 0 to 1 | 1 | `--titlebar-opacity` |
| `sidebarOpacity` | Strength of the sidebar's colour | 0 to 1 | 1 | `--sidebar-opacity` |
| `cardOpacity` | Strength of the cards' colour | 0 to 1 | 1 | `--card-opacity` |
| `dockOpacity` | Strength of the Play bar's colour | 0 to 1 | 1 | `--dock-opacity` |

### `shape`

| Name | What | Values | Without it | In `css` |
|---|---|---|---|---|
| `look` | Look | `legacy`, `redline` | `legacy` | `data-look` |
| `smallRadius` | Corners of small parts | 0 to 12 px | 5 px | `--r1` |
| `controlRadius` | Corners of buttons and lists | 0 to 24 px | 8 px | `--r2` |
| `cardRadius` | Corners of cards and dialogs | 0 to 40 px | 12 px | `--r3` |
| `roundRadius` | Corners of switches and sliders | 0 to 12 px | 12 px | `--round` |
| `lineWidth` | Width of lines | 1 to 3 px | 1 px | `--line-width` |
| `focusWidth` | Width of the keyboard focus | 2 to 4 px | 2 px | `--focus-width` |
| `shadow` | Strength of shadows | 0 to 2 | 1 | `--shadow` |

### `text`

| Name | What | Values | Without it | In `css` |
|---|---|---|---|---|
| `font` | Font | font names | Segoe UI Variable Text | `--font` |
| `headingFont` | Font of headings | font names | Segoe UI Variable Display | `--display` |
| `codeFont` | Font of numbers and code | font names | Cascadia Mono | `--mono` |
| `size` | Text size | 12 to 17 px | 13.5 px | `--size` |
| `headingSize` | Size of headings | 0.7 to 1.5 | 1 | `--heading-size` |
| `weight` | Weight of text | 300 to 500 | 400 | `--weight` |
| `strongWeight` | Weight of names and buttons | 400 to 900 | 600 | `--strong` |
| `headingWeight` | Weight of headings | 300 to 900 | 600 | `--heading-weight` |
| `lineHeight` | Line spacing | 0.9 to 1.4 | 1 | `--leading` |
| `letterSpacing` | Letter spacing | -0.3 to 1 px | 0 px | `--letter-spacing` |

### `layout`

| Name | What | Values | Without it | In `css` |
|---|---|---|---|---|
| `density` | Density | `compact`, `normal`, `roomy` | `normal` | `data-density` |
| `sidebar` | Side of the sidebar | `left`, `right` | `left` | `data-sidebar` |
| `sidebarLook` | Sidebar shows | `full`, `icons` | `full` | `data-sidebar-look` |
| `sidebarWidth` | Width of the sidebar | 200 to 340 px | 228 px | `--sidebar-width` |
| `help` | Help panel | `right`, `left`, `hidden` | `right` | `data-help` |
| `helpWidth` | Width of the help panel | 260 to 480 px | 334 px | `--help-width` |
| `dock` | Place of the Play bar | `bottom`, `top` | `bottom` | `data-dock` |
| `dockHeight` | Height of the Play bar | 60 to 96 px | 68 px | `--dock-height` |
| `titleBarHeight` | Height of the title bar | 52 to 88 px | 60 px | `--titlebar-height` |
| `controlHeight` | Height of buttons and lists | 34 to 46 px | 38 px | `--control-height` |
| `controlWidth` | Width of lists and sliders | 240 to 360 px | 340 px | `--control-width` |
| `contentWidth` | Greatest width of the page | 720 to 2400 px | 1120 px | `--content-width` |
| `contentAlign` | Place of the page | `center`, `left` | `center` | `data-content-align` |
| `everyday` | Everyday settings on the Play page | `shown`, `hidden` | `shown` | `data-everyday` |

### `motion`

| Name | What | Values | Without it | In `css` |
|---|---|---|---|---|
| `animations` | Animations | `on`, `off` | `on` | `data-animations` |
| `speed` | Speed of animations | 0.25 to 4 | 1 | `--speed` |

<!-- made by tools/themes.mjs: end -->

In a small window, or at a large UI scale, the sidebar shows only its icons and the help panel makes room, whatever the
theme says.

## CSS

`css` is a style sheet that counts after the launcher's own. In JSON it is one line of text with `\n` for a new line, so
the editor in the launcher is the easier way.

```css
.nav-item { letter-spacing: 0.02em; }
.card:hover { border-color: var(--accent); }
:root[data-dock="top"] .dock { margin-top: 0; }
```

These names are meant for you and stay:

| Part | Classes |
|---|---|
| Window | `.app`, `.titlebar`, `.search`, `.window-button`, `.body`, `.scroll` (what scrolls), `.page`, `.banner`, `.toast-box`, `.tooltip` |
| Sidebar | `.sidebar`, `.logo`, `.nav`, `.nav-group` (heading), `.nav-item` (`[aria-current]` is the open page), `.nav-pill` (the mark behind it), `.nav-count`, `.sidebar-foot` |
| Page | `.page-head`, `.section`, `.eyebrow` (heading of a section), `.card`, `.panel`, `.item`, `.item-icon`, `.tool`, `.chip`, `.note` |
| Play page | `.play-everyday` (the everyday settings), `.play-everyday-pages` (the ways to their pages), `.play-everyday-rows` (their card) |
| Setting | `.row` (`[data-key="VSync"]` is one of them), `.row-name`, `.row-hint`, `.row-control`, `.dot` (changed) |
| Controls | `.button` with `.accent`, `.normal` or `.ghost`, `.toggle`, `.toggle-track`, `.toggle-knob`, `.seg`, `.seg-item`, `.combo`, `.combo-list`, `.combo-option`, `.slider`, `.slider-value`, `.text`, `.check-box` |
| Help panel | `.inspector`, `.inspector-title`, `.value-box`, `.help` |
| Play bar | `.dock`, `.dock-icon`, `.dock-title`, `.dock-summary`, `.tweak-chip`, `.play`, `.job-bar` |
| Dialogs | `.dialog`, `.dialog-head`, `.dialog-body`, `.dialog-foot` |

With `"look": "redline"`, `body` draws the hatching, `.titlebar::before` and `.titlebar::after` the scale under the title
bar, and the corners of `.play`, `.button.accent`, `.dock-icon`, `.item-icon`, `.logo-box` and `.nav-pill` are cut with
`clip-path`, which `clip-path: none` takes back.

Use the variables of the tables for colours and sizes, so that your CSS goes along when you change the theme. These are
worth knowing too: `--space` (1, scales every distance), `--control` (the height of a control), `--disabled` (how visible
a control is that cannot be used), `--shadow-list`, `--shadow-toast`, `--shadow-dialog`, and `--titlebar-fill`,
`--sidebar-fill`, `--card-fill`, `--dock-fill` (what these parts are filled with). `body::before` draws the gradient and
`body::after` the image, which is no variable because it can be too large for one. Other names can change with an update.

In the contrast themes of Windows `css`, the gradient and the image do not count. With *Animation effects* off in Windows,
or `animations` off in the theme, the launcher takes every animation, transition and smooth scrolling out of the `css`.
Only an animated picture goes on.

## Is a theme from someone else safe?

It cannot run anything, read anything or load anything from the internet: addresses in it do nothing. But `css` can hide
or repaint any part of the window, also the text of a question. So the launcher asks before it imports a theme with
`css`, and look twice before you answer a question that looks odd.

## The way back

- Press `Ctrl+Shift+F8` in the window. It works at any time, also in a question, and brings back the built-in theme that
  yours is based on. While the launcher still asks about a theme, that is the built-in one from before you chose it.
- If you cannot get that far, close the launcher and start it with `-DefaultTheme`, which does the same.
- Both turn your theme off until you choose it again under *Theme*. Its file stays.
- When a theme has `css`, changes the layout, or has a `text` that can hardly be told from `bg` or `surface`, the launcher
  asks whether you can still use the window. It does not check the other colours or the image. Without an answer within 15
  seconds it goes back by itself. With `css` it asks twice, the second time with the CSS off, so that nothing can cover or
  change the question.
- What you change in the file of the theme that is on shows at once. When it is `css` or the layout, the next start asks
  about it, and until you keep it the game's menus have the colours of the base theme.
- Or choose one of the built-in themes on *System*.
