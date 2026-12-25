# vnport

vnport plays visual novels without the runtime they shipped with, on the
desktop and on Android. A set of Python tools turns your copy of a game into
a single pack file, and a player written in Rust runs that pack. SDL2
provides the window, input and sound, and wgpu draws, on Vulkan or OpenGL
ES 3.

It has three engines:

| Engine | Games | Pack tool |
| --- | --- | --- |
| LiveMaker (`player/lmcore`) | made with LiveMaker, mostly on its LiveNovel template | `tools/pack.py` |
| Utage (`player/utcore`) | made with Utage 3 or 4 for Unity | `tools/utage_pack.py` |
| Unistage (`player/uscore`) | Unity games whose story is a table of commands and whose characters are Spine skeletons | `tools/unistage_pack.py` |

All three are reimplementations. They run the game's own scripts and draw
its own screens, so menus and settings look and work as they do in the
original. Unistage is vnport's own name for its third engine.

vnport is not affiliated with the authors of LiveMaker, Utage or Spine, or
of any game, and it contains none of their code. It contains no game data:
you need your own copy of a game to build a pack from it.

## Status

The desktop player is tested on Linux. Windows and macOS should build but
are untested.

LiveMaker has been tested with three commercial games built on the standard
LiveNovel template, on desktop and in the Android emulator. They play from
title to ending, including saving and loading, the system menu, options, the
CG album and scene replay. Games that rely on features those three don't use
will probably hit gaps. Known ones:

- Only one font: every font name renders with the font in the pack.
- No MIDI output, and display mode and full screen settings are ignored.
- The screen size comes from the title menu file
  (`タイトルコントロール.lpm`), with 1024x768 as the fallback. Games that
  don't use the LiveNovel title screen may need a different size.

Utage covers the scenario commands, the uGUI screens (title, settings, save
and load, backlog, galleries, name entry), stage videos and card decks. A
game's own C# code is not run, so screens and commands that a developer
added may be missing.

Unistage is new and has been tested with one game. It plays that game from
title to ending on desktop, and starts and plays in an Android 5 emulator.
Known gaps:

- No save slots yet. Settings and the lines you have read are kept, but your
  place in the story is lost when the player closes.
- It has not been tried on a real phone, or with a GPU on Android.
- A Spine file that uses a feature the engine doesn't know is refused.

Bug reports with the script involved are welcome.

## Layout

```
player/vnpak     reads game.pak
player/vnrender  drawing: wgpu, with SDL's own renderer as the fallback
player/vnhost    window, input, sound, video, pictures, glyphs, save folder
player/lmcore    the LiveMaker engine: script VM, components, text, saves
player/utcore    the Utage engine: scenario commands, uGUI layout, saves
player/uscore    the Unistage engine: scenario, stage, menus, settings
player/vnunity   uGUI layout and line breaking, for both Unity engines
player/vnspine   reads Spine's JSON skeletons and moves them; written from
                 the published file format, without Spine's runtime code
player/vnapp     the player: one frontend per engine (desktop binary
                 vnplayer, Android libmain.so)
tools/           pack building (Python) and Android build scripts
android/         Gradle project around SDL2's Android Java glue
```

An engine never draws anything itself. Each frame it says what to draw
where, and its frontend passes that to the renderer. `lmheadless` uses the
LiveMaker engine with no window, for automated play testing.

### Adding an engine

1. Write the engine as a crate without platform code, like `lmcore`,
   `utcore` and `uscore`. It can read its files through `vnpak::Pak`.
2. Add a module to `vnapp` with a `run` function. It makes a `vnhost::Host`
   and passes it to `vnhost::run` with a type that implements
   `vnhost::Player`. Its `frame` method gets the input of each frame, in the
   game's own coordinates, and draws with `h.r`.
3. Add the engine to `ENGINES` in `player/vnapp/src/lib.rs`, under the name
   its packs have as `"engine"` in `game.json`.

## Making a pack

Each engine has its own tool. Pack files contain the game's data: don't
publish them.

Requirements: [uv](https://docs.astral.sh/uv/) and a CJK font (Noto Sans
CJK by default). `uv` installs the Python dependencies, including
[pylivemaker](https://github.com/pmrowla/pylivemaker), on first run.

For a LiveMaker game:

```sh
uv run tools/pack.py /path/to/Game.exe out/mygame
```

This extracts the game's archive, compiles its scripts to JSON, converts
its images to PNG, and writes `out/mygame/game.pak`.

For a Utage game, point `tools/utage_pack.py` at the game folder (the
one holding `<Name>_Data`). It reads the Unity data with UnityPy and
TypeTreeGeneratorAPI. `--patch file.zip` (repeatable) lays a patch
archive's files over the game's before packing:

```sh
uv run tools/utage_pack.py /path/to/GameFolder out/mygame
```

For a Unistage game, use `tools/unistage_pack.py` in the same way:

```sh
uv run tools/unistage_pack.py /path/to/GameFolder out/mygame
```

The font is subset to the characters the game uses and stored in the
pack. Set `VNPORT_FONT` to use a font other than
`/usr/share/fonts/noto-cjk/NotoSansCJK-Light.ttc`.

## Desktop

Requirements: Rust and the SDL2 development library.

```sh
cd player
cargo run --release --bin vnplayer -- ../out/mygame/game.pak
```

In LiveMaker games, right click opens the system menu and closes menus, as
in the original. Saves go to SDL's preference directory, for example
`~/.local/share/VNPort/<title>/` on Linux.

The player draws with Vulkan if it can, then tries OpenGL ES 3, then SDL's
own renderer. `VNPORT_RENDERER=vulkan`, `gl` or `sdl` picks one. The log says
which one is in use. SDL's renderer leaves out blur and similar effects.

## Android

The APK holds the player and one game pack. It runs on Android 5.0
(API 21) and newer, on 32- and 64-bit ARM. A tap is a left click; a long
press or the Back button is a right click.

Vulkan is used from Android 10. Older versions start with OpenGL ES 3,
because their Vulkan drivers are often broken, and devices that only have
OpenGL ES 2 use SDL's renderer.

### One-time setup

Everything goes under `$VNPORT_HOME` (default `~/.local/share/vnport`).
The NDK refuses paths with spaces, so keep it out of such paths.

1. JDK 17. Set `VNPORT_JAVA_HOME` if it isn't at
   `/usr/lib/jvm/java-17-openjdk`.
2. Android command-line tools, unpacked to
   `$VNPORT_HOME/android-sdk/cmdline-tools/latest`. Then install the rest
   (read and accept the SDK licences yourself when asked):

   ```sh
   tools/sdkmanager.sh "platforms;android-34" "build-tools;35.0.0" "ndk;27.3.13750724"
   ```
3. SDL2 2.32.10 source, unpacked to `$VNPORT_HOME/SDL2-2.32.10`.
4. Rust targets and cargo-ndk:

   ```sh
   rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
   cargo install cargo-ndk
   ```

### Building

```sh
tools/build_android.sh out/mygame/game.pak mygame "My Game"
```

This writes `dist/mygame.apk` with the package name `io.vnport.mygame`.
The title is optional and defaults to the project name in the pack.
`VNPORT_ICON=icon.png` sets a launcher icon, `VNPORT_VERSION` sets the
version code and `VNPORT_VERSION_NAME` the version shown to users.
`VNPORT_ABIS=x86_64` builds an emulator-only APK instead.

### Signing

Without a release key the APK keeps Gradle's debug signature, which is
fine for your own devices. To sign with your own key, create a PKCS12
keystore and put its passphrase in a file:

```sh
mkdir -p ~/.local/share/vnport/signing
keytool -genkeypair -storetype PKCS12 -keyalg RSA -keysize 4096 -validity 10000 \
  -alias key -keystore ~/.local/share/vnport/signing/vnport-release.p12
# then write the passphrase to ~/.local/share/vnport/signing/passphrase
```

`build_android.sh` signs with it automatically. `tools/sign_apk.sh` re-signs
existing APKs. `VNPORT_KS`, `VNPORT_KS_ALIAS` and `VNPORT_KS_PASS_FILE`
point it elsewhere. Keep the keystore and passphrase out of the repository:
Android only installs an update signed with the same key.

## Testing and debugging

`vnplayer` reads a few environment variables for scripted runs:

| Variable | Effect |
| --- | --- |
| `LM_SCRIPT` | timed input, e.g. `2500:click:202:668,5000:rclick,6000:type:text,7000:key:13` |
| `LM_SHOT_AT`, `LM_SHOT_DIR` | screenshots at these times (ms) |
| `LM_EXIT_AT` | quit at this time (ms) |
| `LM_HIT` | log components and hit testing at each screenshot |
| `LM_TRACE` | log every script command executed |
| `UT_SCRIPT` | commands for Utage games, e.g. `wait 90; shot a.png; click 960 540; quit` (see `player/vnapp/src/ut_script.rs`) |
| `UT_WINDOW` | window size for Utage games, e.g. `1280x720` |
| `US_SCRIPT` | the same for Unistage games, e.g. `wait 200; key enter; line 3; shot a.png; quit`. `read 0` plays to the end and takes the first choice each time (see `player/vnapp/src/us_script.rs`) |
| `US_TOUCH` | show Unistage menus as on a phone |
| `VNPORT_STEP` | make every frame this many ms long, so that two runs give the same screenshots |

After a change to the renderer, `cargo run --release -p vnrender --example
compare` draws one picture with every renderer that works on your machine
and prints how far each is from SDL's.

`lmheadless` plays a game with no window, clicking through text and menus:

```sh
cd player
LM_PICK=rand:7 cargo run --release --bin lmheadless -- ../out/mygame/game.pak 3600 300
```

The arguments are simulated seconds and the click interval in ms.
`LM_PICK=rand:SEED` picks menu items at random, and `LM_DUMP` prints the
component tree every ten seconds. Every few seconds it reports how many
lines have been read, which is a quick way to spot a game that stalls.

`tools/export_lsb.py out/mygame/extracted scripts/` writes each script of
an unpacked game as readable JSON (`pack.py` leaves the unpacked game in
`extracted/`). `tools/inventory.py scripts/` then counts the commands,
functions and properties they use, which shows what a new game needs from
the engine.

## Licence

vnport is free software under the GNU General Public License, version 3
or (at your option) any later version. See [LICENSE](LICENSE).

Third-party parts:

- `android/app/src/main/java/org/libsdl/` and the default launcher icons
  come from [SDL](https://www.libsdl.org/) under the zlib licence (see the
  file headers).
- The Gradle wrapper is under the Apache License 2.0.
- The tools use [pylivemaker](https://github.com/pmrowla/pylivemaker)
  (GPLv3 or later) to read LiveMaker archives, scripts and images.
- Packs include a subset of the font you build them with. Noto Sans CJK is
  under the SIL Open Font License 1.1, which allows this.

## Thanks

pylivemaker by Peter Rowlands and contributors made this possible: its
readers for LiveMaker's formats and its copy of the LiveNovel manual
explained how the engine is meant to behave.
