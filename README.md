# Matter dimmer switch (ESP32-H2, Matter over Thread)

A battery-switch prototype that controls a Matter light directly through
**bindings** and shows the light's brightness, obtained via a **subscription**,
on a SparkFun Micro OLED (SSD1306, 64x48, LCD-22495).

```
 ┌──────────── ESP32-H2 ────────────────────────────────────────────────┐
 │ main/ (C++)                         components/switch_app/rust/      │
 │  app_main.cpp   esp-matter node     ┌──────────────────────────────┐ │
 │                 Color Dimmer Sw ep1 │ firmware.rs  app thread,     │ │
 │  matter_glue.cpp  matter_*() ◄──────┤   GPIO + I2C (esp-idf-hal),  │ │
 │                   commands          │   SSD1306, event queue       │ │
 │                   subscriptions ───►│ app.rs      state machine    │ │
 │                   switch_app_post_*()│ buttons.rs  click/hold      │ │
 │                                     │ display.rs  64x48 layout     │ │
 │                                     └──────────────────────────────┘ │
 └──────────────────────────────────────────────────────────────────────┘
         │ Thread (802.15.4)                      ▲ BLE (commissioning)
   ┌─────┴─────┐       ┌────────────────────────┐ │
   │ KAJPLATS  │◄─────►│ PC: otbr-agent + nRF52840 RCP, chip-tool │
   └───────────┘       └────────────────────────┘
```

* **Matter stack**: [esp-matter](https://github.com/espressif/esp-matter) (C++). The
  switch is a Color Dimmer Switch device (OnOff, LevelControl and ColorControl
  clients, Binding server).
* **Application in Rust** on top of ESP-IDF: Rust `std` (target
  `riscv32imac-esp-espidf`), [esp-idf-hal](https://github.com/esp-rs/esp-idf) for
  GPIO/I2C and esp-idf-svc for logging. The crate is an ESP-IDF component, built
  CMake-first like the `cmake` variant of
  [esp-idf-template](https://github.com/esp-rs/esp-idf-template): esp-idf-sys
  generates bindings for this exact IDF build instead of building IDF itself.
  * Rust runs its own thread. It owns the buttons, the OLED and the app state.
  * The C++ Matter layer starts it with `switch_app_start()` and posts light
    reports with the thread-safe `switch_app_post_*()` functions.
  * Rust sends commands through the `matter_*()` functions in `matter_glue.cpp`.
  * The FFI contract is in `components/switch_app/include/switch_app.h`.
* **Two modes**, toggled by **double-clicking** either button:
  * *Brightness* (LevelControl):
    * click: `StepWithOnOff` ±25 (≈10 %)
    * hold: `MoveWithOnOff` at 100 units/s, then `StopWithOnOff` on release
  * *White* (ColorControl color temperature; Up = cooler, Down = warmer):
    * click: `StepColorTemperature` by 1/10 of the bulb's physical range
    * hold: `MoveColorTemperature` across the full range in ~2.5 s, then
      `StopMoveStep` on release

  Commands go to every entry in the switch's binding table (unicast or group).
  A single click is sent after a 300 ms double-click window.
* **Subscription**: for every bound light the switch subscribes to `OnOff`,
  `CurrentLevel`, `ColorTemperatureMireds` and `ColorTempPhysicalMin/MaxMireds`
  (min interval 0 s, max 60 s, auto-resubscribe). Lights without color
  temperature support show `--` in White mode. It rebuilds the
  subscriptions when the bindings change, and retries failed ones every 15 s.
* **Display**: the header shows the link status (`Pair me`, `No bind`, `Linking`,
  `Offline`), or the mode (`Bright` / `White`) when online. Below it:
  * brightness in % or `OFF`, with a brightness bar
  * in White mode: color temperature in Kelvin, with a warm→cool bar The display inverts and blinks while
  Identify is active. While a button is held, it estimates the level locally and
  re-anchors on every report from the light.
* **Factory reset**: hold both buttons for 5 s. The display counts down.

## Hardware

| Function        | ESP32-H2 GPIO | Notes                                   |
|-----------------|---------------|-----------------------------------------|
| Up button       | 10            | to GND, internal pull-up                |
| Down button     | 11            | to GND, internal pull-up                |
| OLED SDA        | 12            | Qwiic blue                              |
| OLED SCL        | 22            | Qwiic yellow                            |
| OLED 3V3 / GND  | 3V3 / GND     | Qwiic red / black                       |

These pins avoid the strapping pins (2, 3, 8, 9, 25), USB (26, 27) and UART0
(23, 24). All pins and the OLED address (default `0x3D`) can be changed under
`idf.py menuconfig` → *Dimmer switch*.

## Toolchain (already set up on this machine)

| What | Where |
|---|---|
| ESP-IDF v6.0.2 (recommended by esp-matter) | `~/.espressif/v6.0.2/esp-idf` (installed with `eim`) |
| esp-matter + connectedhomeip | `~/esp/esp-matter` |
| OpenThread RCP firmware (flashed on the dongle) | `~/esp/ot-nrf528xx/build/bin/ot-rcp.zip` |
| otbr-agent / ot-ctl (user-space build) | `~/esp/ot-br-posix/build` |
| nrfutil | `~/.local/bin/nrfutil` |
| chip-tool | snap |
| Rust nightly + `rust-src` (for `-Zbuild-std`; pinned by `rust-toolchain.toml`) | rustup |

The OTBR was built with:

```sh
cd ~/esp/ot-br-posix
cmake -S . -B build -GNinja -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTING=OFF \
  -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DOTBR_VENDOR_NAME=OpenThread -DOTBR_PRODUCT_NAME=BorderRouter \
  -DOTBR_REST=ON -DOTBR_NAT64=OFF -DOTBR_BACKBONE_ROUTER=OFF -DOTBR_TREL=OFF -DOTBR_DBUS=OFF \
  -DOTBR_NOTIFY_UPSTART=OFF
ninja -C build
```

Note: esp-matter's `install.sh` bootstrap fails while building `pycairo` for the
Matter host Python tools, because `libcairo2-dev` is not installed. Those tools
are not needed for the firmware. The firmware's Python requirements were then
installed with `./install.sh --no-bootstrap --no-host-tool`.

## Build & flash

```sh
source tools/env.sh            # IDF v6.0.2 + esp-matter environment
idf.py set-target esp32h2      # first time only
idf.py build
idf.py -p /dev/ttyACM1 flash monitor   # the dongle is usually ttyACM0
```

The first build compiles Rust std from source and generates the esp-idf-sys
bindings, which takes several minutes. Whenever CMake reconfigures, cargo starts
from a clean state: esp-idf-sys does not notice changes to the component list.

`components/switch_app/rust/patches/esp-idf-sys` is a patched copy of
esp-idf-sys 0.38.1. It works around a build failure with ESP-IDF 6; see the
README in that directory.

The partition table uses a single 3.8 MB app partition and no OTA slots. Matter
plus Rust std does not fit in the two 1.9 MB OTA slots of a 4 MB flash, and OTA
is disabled anyway.

Run the Rust unit tests on the host (the hardware-independent modules):

```sh
cd components/switch_app/rust && cargo test
```

## Bring-up

1. **Start the Border Router** (terminal 1, keep it running):
   ```sh
   tools/otbr.sh start
   ```
2. **Form a Thread network** (first time only; OTBR keeps it in `/var/lib/thread`):
   ```sh
   tools/otbr.sh form
   ```
3. **Commission the switch** over BLE. It shows `Pair me` and uses the test
   passcode 20202021 and discriminator 3840:
   ```sh
   tools/matter.sh pair-switch
   ```
4. **Commission the KAJPLATS bulb** with the setup code on the bulb or its box.
   If it is already paired with another ecosystem (e.g. DIRIGERA), either open
   a pairing window there (multi-admin) and use that code, or factory-reset the
   bulb first.
   ```sh
   tools/matter.sh pair-light MT:XXXXXXXXXXXXXXXXXXX   # or the 11-digit code
   tools/matter.sh light-endpoints                     # check the light endpoint, default 1
   ```
5. **Grant the switch access to the light** (ACL on the light):
   ```sh
   tools/matter.sh acl
   ```
6. **Bind the switch to the light**. The switch should go `Linking` → `Online`
   and show the bulb's brightness:
   ```sh
   tools/matter.sh bind
   ```

`SWITCH_NODE`, `LIGHT_NODE` and `LIGHT_EP` can be overridden in the environment.

## Re-commissioning after a factory reset

On Thread, a device registers its Matter name with the Border Router's SRP
server. The name is derived from fabric + node ID and owned by a per-device key.
If a device is wiped without unregistering, the server keeps the old entry. When
the device is commissioned again with the same node ID, the server rejects the
new registration: the switch logs `SRP update error: domain name or RRset is
duplicated` and chip-tool times out with `CASE_Sigma1` retries.

* The **two-button reset** on the switch unregisters first, so it is safe.
  `matter esp factoryreset` on the console does not unregister.
* Best practice is `tools/matter.sh unpair 1` before resetting. This removes
  the fabric, and the device unregisters itself.
* To clean up a stale entry: `tools/otbr.sh srp-hosts` lists the registrations,
  `tools/otbr.sh srp-clear` drops all of them (live devices register again).

## Debugging

* Serial console: `matter help`, e.g. `matter esp factoryreset` or `matter esp diagnostics mem-dump`.
* Logs with tag `matter_glue` show CASE sessions, subscription state and every
  attribute report; tags `switch_app::*` show messages from the Rust side.
* `tools/otbr.sh ctl srp server host` lists the devices that registered with the
  Border Router.
