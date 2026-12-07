# jaxe-coop: how it is built

Two games, each running its own world, kept looking like one. This page says what
each part is for and how a new synced thing is added. The measured facts behind the
choices are in the commit messages and in each module's head.

## Layers

| Layer | Modules | What it does |
|---|---|---|
| Wire | `proto` | Every datagram's bytes. Fixed sizes, checked on decode. `VERSION` rises when a layout changes. |
| Link | `session`, `net`, `reliable` | Connection, sequence numbers, loss and counts by type. The net thread waits on the socket with a poll (never a receive timeout: it drops datagrams under load) and runs above the game's threads. |
| Time | `smooth`, `clock` | Where a thing is *now*: updates are stamped by the sender and run on by ping, velocity and acceleration. The same for the time of day. |
| Rules | `puppet`, `crowd`, `pool`, `elect` | Pure decisions with tests: how a copy is moved, who is in the crowd, which copy is reused, which script thread the tick runs in. No game calls. |
| Game | `game`, `natives`, `table` | The only code that calls the game. One tick a frame in one script thread, in steps (`read`, `share`, `ghost`, `vehicle`, `crowd`, `world`, `outfit`), each timed. |

A rule goes in a pure module with a test; `game.rs` only reads the game, asks the
rule, and does what it says. That is what lets most of co-op be tested without the game.

## Two ways to send

- **State** (player, vehicle, crowd entries, clock and weather): whole in every
  datagram and replaced by the next, so a lost one costs nothing. Sent on a beat, and
  only when the game has read a new one. The receiver predicts to now.
- **Sent until heard** (`reliable`: vehicle looks, crowd outfits): large things that
  change rarely. Numbered, sent again until acknowledged, shown once. The sender
  looks at the thing again now and then and sends it only when it changed; a new
  connection is sent all of them.

To add a synced thing: pick one of the two, add its body to `proto` (with a round-trip
test), carry it in `session` (an `Event` in, a field out), pass it through `net::Shared`,
and give `game.rs` a step that reads it on one side and applies it on the other. Put
any decision in a rule module. Add its counts to the status line.

## Copies

A copy is made when the host's crowd has an entry the guest does not show, and deleted
when the entry goes. Only what the player can tell apart is made the same:
- **Model and look:** for every copy (the look is a vehicle's mod items).
- **Outfit:** only for people on foot.
- **A car's driver:** made of a model already loaded (a walking copy's), not the host's.
  It is made of the host's model only when the player is within 8 m of the car while it
  stands.

**Note, later:** make the driver true on other interactions too, such as the car being
hit, the driver being aimed at, or being pulled out.

Reusing copies (`pool`: parked frozen, hidden, under the ground, then taken by the next
entry of the model) and keeping the guest's own crowd as copies (`adopt`) are built but
**off** (`JAXE_COOP_POOL`, `JAXE_COOP_ADOPT`). With the pool on, the guest crashed in the
game's own code within 1 to 5 minutes, in 3 runs out of 3. With it off, it ran 6 minutes
cleanly, twice. Making copies costs little: 390 were made in 6 minutes with none failed,
at about 0.3 ms a tick for the whole crowd.

## On screen

What co-op shows (status, the other player's name tag, notices) is panels built in
`src/screen` from `ui.rs` and `control.rs`, handed to a sink by `screen/feed.rs`. The
default, `overlay=auto`, is the program's places where it has them (`Host::has_places`:
the shell says so; jaxe's does) and co-op's own windows where it does not:

- **jaxe's overlay places** (`overlay=host`): the program draws the panels inside the
  game's picture and calls `feed::tick` at each present.
- **Co-op's own windows** (`overlay=window` in `settings.ini`, or `set overlay window`):
  `screen/window` draws them itself, for a fork with no overlay places. One thread of
  co-op's makes a layered, click-through, never active window per panel, owned by the
  game's window, and runs the feed itself (16 ms frames while the tag or a notice moves,
  100 ms otherwise, 250 ms while the game is minimised; the present's tick then does
  nothing). A panel is drawn (a copy of jaxe's renderer, `window/raster.rs`) only when it
  changes; the tag's window is only moved when the tag moves. The windows are put back
  just above the game's if it is raised over them. In exclusive fullscreen they cannot
  show. The live reload ends the thread and its windows before the DLL is unloaded
  (`window::stop` in `entry::shutdown`); each load registers its own window class.

**Co-op's menu** (`screen/window/menu.rs`, window mode): F7 while the game has the
keyboard (or `open` on the debug port's `menu` command) opens a window of its own over
the game's that takes the keyboard until Esc, F7 or the game taking it back (the mouse
passes through: jaxe reads it raw for the camera from any window of the game's process,
so a menu of the same process cannot keep it from the camera). On top,
the state in large letters with the other player and their ping, and the ping of the
last 15 s as bars; under it four tabs: Session (host, join an address typed or from the
clipboard or a recent host, leave, copy my address, your name), Player (the other
player's distance, ping, loss, data, and Teleport to them: the `meet` command), Sync
(their crowd, clock, weather, character, how they move) and Screen (status panel,
notices, where the panels are drawn). Keys only: Enter does, Up/Down move, Left/Right (or
Tab) change tab, Backspace and typing where an address or a name is asked. Its commands are `control::command`'s, run on a
thread of their own (as the settings menu's Co-op page does).

`examples/overlay_window.rs` runs the windows over a stand-in game window, prints what
they cost and checks the teardown (`menu` as an argument: with the menu open).

## Order of work

Done:
- loss under load;
- counts by type;
- states sent when read anew;
- looks and outfits sent until heard;
- the guest's clock held to the host's;
- each run judged from both games' numbers.

Reuse was tried and put aside (see Copies).

Measured: the tick runs on about 80% of frames, so moving copies every frame would gain
little (item 1 below is dropped).

Next, each needing a run of both games to judge:
1. **Ticks against frames.** The status line now says how many frames the tick's
   thread missed and whether some script called on every frame. If it did, moving
   copies moves to every frame (the making of copies stays in the one thread).
2. **The guest's own traffic.** Its vehicles with a driver are still removed (the
   driver's own driving would fight the copy's): keep those too, once the rest is seen
   to work. Its crowd that the nearby lists never show needs a walk of the game's pools.
3. **Send less.** A crowd entry is sent only when the guest's prediction of it would
   be wrong (dead reckoning) and less often far away. Needs the guest to run an entry
   on for longer than 250 ms without an update. Worth it when the byte counts say so.
4. **Vehicle inputs.** Throttle, brake and steering for the other player's vehicle,
   so its copy drives with the game's own physics and only the error is blended out.
5. **Events.** Ragdoll, shots, damage, getting in and out: sent until heard.
6. **Whose crowd.** Each player owns what is nearest them and hands it over, in place
   of the host owning all of it.
