# Changelog

All notable changes are listed here. Versions follow
[Semantic Versioning](https://semver.org). The release workflow refuses to
publish a version without a section in this file.

## [Unreleased]

### Added

- **Contexts** shows what a switch does before you switch: choose a context, and the page
  draws the monitors as it leaves them and lists what changes on this computer, from what
  to what, and which programs run then. Nothing changes until you press the button.
- **Pause outer edges** on the Arrangement page and in the menu of the tray or menu bar icon
  keeps the pointer here at the edges of the screens. The other computers keep their places,
  and the pointer still enters a monitor that shows one. **Resume edges** ends it, and so
  does a restart of the background service. `edges`, `edges pause` and `edges resume` do the
  same on the command line.
- While another computer gets this one's camera or microphone, the menu of the tray or menu
  bar icon says so at the top, with the name of that computer, and can revoke the access.
- **Copy here** on the Clipboard page puts an older copy on this computer only. The arrow
  beside it names the devices that share the clipboard, and **Copy and share** sends the
  copy to them. If other devices share by then, nothing is sent until you saw their names.
- `clipboard copy <n> here` and `clipboard copy <n> to <device>[,<device>...]` do the same
  on the command line. `clipboard copy <n>` still sends it to every device that shares.
- **Save current setup** asks who saves. At first only this computer does; select others
  to have them save and switch their own setups too. A computer whose screen or sound you
  use here need not be selected. One that refuses or goes offline stays in the context, and
  **Update** saves its part later.
- `context save-here <name>` and `context save-with <device>[,<device>...] <name>` do the
  same on the command line. `context save <name>` still asks every connected device.
- After you changed the volume by hand, **Keep 35% in Work** saves only that in the active
  context. Before, updating the context saved the whole setup, on every computer in it.
- `context <context> keep <device>` does the same on the command line, and
  `context show` also lists what a switch would change now.

### Changed

- **Contexts** has one page for the chosen context instead of a card for each. Update,
  Rename and Delete are under **More**, which says what an update saves and which
  computers it asks. All settings and actions are under **Saved settings and actions**.
- Copying an entry of the Clipboard page again no longer sends it to other computers. What
  you copy in your apps is shared as before.
- Saving in the app no longer asks every connected computer.
- After a save the new context shows, with who saved it. The active context stays.
- The result of the last switch says on which computers it was not applied, and how to
  prepare one that has no part of the context. A display or sound that the active context
  asks for and that does not run has a line of its own with the reason.

### Fixed

- A permission that was withdrawn while the disk could not be written came back with the
  next start of the service, and withdrawing it again said that all was well. The error now
  says so, and asking again saves it. A permission that cannot be saved is no longer given.
- The sentence under the drawing of the monitors no longer says that the pointer stays
  here when a monitor shows another computer, whose picture it can enter.
- On a Mac, **Camera** said that it needs OBS Studio until Workstation Fabric was
  restarted, if the camera extension of OBS was allowed while it ran. It now sees the
  camera within seconds. Where macOS still hides it, as it may after an update of OBS,
  the app says to restart it.
- On a computer too slow for a display's or camera's frames, or too busy, the picture stood
  still for good. It now shows fewer pictures a second.
- After a computer stood still for a few seconds, a display that it showed closed with "no
  more data from the peer", and after half a second control ended with "input timeout",
  although the other computer had kept sending. Both now go on.
- A paired computer that sent damaged frame numbers could stop the service's sound, and one
  that sent a pointer position far outside could end its control or click on the wrong monitor.
- A sound output that changed its format while it played, as a headset that turns its
  microphone on, could play a moment of garbled sound.
- Moving the pointer off another computer and right back onto it could be refused as busy.
- A file that was cut off because both computers connected at the same moment, and then
  arrived, was also listed as failed. If the disk was nearly full, it could be refused.
- After you copied an entry with a file that had changed since again, it could be sent a
  second time, and **Copy here** could send it to the other computers.
- An older version that sent an empty clipboard emptied this one's.
- Interrupting `accept` left the pairing window open, and another try was refused until it
  closed by itself. A computer with a copy of this one's identity can no longer be paired.
- After a new identity, switching to a context failed to remove the key maps of the
  computers that were paired before.
- A 17th display was shown but gone after a restart of the background service. It is now
  refused with the reason.
- **Wake** said that it sent its packet to a computer that no network here reaches. It now
  says that it is not on a network of this one.
- Long texts with Windows line ends lost their end when they were copied: on Windows from
  about half a million characters on, and on Linux also in other forms. What fits into 1 MiB
  now arrives whole, and what does not is refused with the reason.
- Pause pressed on the controlling computer switched Num Lock on a controlled Windows PC, and
  Num Lock did nothing there. Alt+PrintScreen and Ctrl+Break stayed on a controlling Windows
  PC, and media keys of some keyboards typed letters.
- A stream could begin with a picture that viewers had to drop, if the encoder wrote only
  some of its parameter sets into it.
- On Linux with Wayland, moving the pointer between two monitors that both show the other
  computer ended control, or left the pointer there beside where it was here.
- HTML from pages that bring the marks of a copied part themselves was pasted with parts of
  the page around it.
- A viewer whose window was minimized could stop, and damaged video of a peer is refused in
  more cases.
- A computer that connected while the background service was still starting was missing from
  its events, its hardware address for **Wake** was not learned, and a dark display stayed dark.
- Copying the same file or image again showed no notification, not even when it failed.
- `listen` failed again with the old refusal right after the other computer had allowed it.
- `accept` ended when an earlier `pair` failed, although its window was still open.
- `context "input" quiet on` works for a context with the name of a setting, and an empty
  argument of a program that a context opens is no longer lost.
- A display lost its **Stop** button and its place in the drawing of the monitors when its
  monitor became the main one or got another scale.
- Errors from the start of the app stayed in English in the other languages. So did parts of
  some errors of the background service, where the identity key is, and what `allow` says when
  there is no camera or sound to share.
- A theme whose text cannot be read on the selected entry or on a warning is now refused when
  you import or change one. A theme that you saved before stays as it is.
- `wsf update --check --json` printed nothing in a build without updates, or without the
  system's certificates. It now prints the report with the reason.
- A display that you opened on a monitor in the moment after you closed the one before could
  be lost. A computer that was asked for the same display twice at once could stream it twice.
- A file sent in the moment a connection ended was missing from the transfers until it started.
- On Windows, switching to a context again failed for a window that does not get as small as
  half of the screen, and placing a minimized window on a half brought it to the front.
- On Linux with Wayland, the wheel over the bar of a window with a picture, or a click at the
  edge of another monitor, could still go to the other computer in the moment after the pointer
  left the picture.
- On Linux, `wsf update` could not unpack the release with a `--home` whose first folder has a
  colon in its name.

## [0.6.0] - 2026-12-23

Use the webcam of one computer in a call on another, start a computer over the
network, and use the app in nine languages. Install this version on each computer. The
camera ran on one Windows PC, not yet between two computers, in a call app or on a Mac.

### Added

- **Camera**, on the page that is now called **Sound and camera** and in the tray, feeds
  the webcam of another computer to the OBS Virtual Camera of this one, which call apps
  such as Slack and Zoom can pick. It needs the free OBS Studio on the computer with the
  call. Windows and macOS only. The Guide has a topic for it.
- A permission for it, "Use this PC's camera", off until you allow it. The webcam is on
  only while the switch on the other computer is on.
- The app in English, Portuguese (Brazil), Spanish (Latin America), German, French,
  Russian, Simplified Chinese, Korean and Japanese. It starts in the system's language;
  **Settings > Language** picks another one. The command line stays in English.
- **Wake** also starts a computer that is off or asleep, if wake-on-LAN is on in its
  firmware and the two have been connected before. `wol <device> on` does so when you
  show its screen or listen to it. Tried between two Linux computers only.
- **Settings > Let several devices control this PC at once**, off at first: a second
  computer is let in while another one controls this one.
- A notification says when copied images or files that take more than two seconds can be
  pasted on the other computer, or why they did not get there. **Settings > Notify me
  about copied files** turns it off.
- On Wayland, `bar <device> on` gives the pictures of another computer a bar to minimize,
  restore and close them.
- On Wayland, with `WSF_LOCAL_SHORTCUTS=1` set for the service, shortcuts such as Alt+Tab
  stay on this computer while you control another one through its picture.
- The command line does what only the app could: `wsf start-at-sign-in on`,
  `wsf virtual-microphone install` on a Mac, `wsf console diagnostics` and `wsf restart`.
  `wsf console help <command>` explains each command with an example.
- Build options for those who compile it themselves: `lan-only` drops traffic outside
  private networks, and a build without `updates` holds no HTTP client.

### Changed

- The window uses its whole width, and it can be as small as 460x420: rows and buttons
  fold, and the sidebar shows only its icons.
- `wsf console <command>` waits for the result, prints it and exits with 1 if the command
  failed. Ctrl+C stops only the waiting.
- `wsf console` keeps a quoted path with spaces together.
- The app connects again by itself when the service comes back.

### Fixed

- On Wayland, the pointer was off by the black bars on a picture with another shape than
  its monitor.
- On Wayland, a picture that you closed with the desktop's own means opened again after a
  moment. It now stays closed until the service starts again.

## [0.5.0] - 2026-12-22

Wake another computer's display from here, and keep it from locking while you work.
Install this version on each computer, because both need it on both ends. They ran
between a Windows and a Linux virtual machine, not yet on a Mac or between two real
computers.

### Added

- **Wake** on the Devices page and in the tray turns on the display of another
  computer. That computer must let this one control it or stay awake together with it.
  Taking control turns the display on too.
- "Stay awake together", off until both computers allow it: while you use one, the
  other does not lock or go dark from inactivity. Locking by hand and company policies
  still apply.
- "Type on this PC's lock screen" in the Settings of a Windows PC: computers that may
  control it can type its password. Turning it on takes an administrator's yes. It never
  answers when Windows asks for an administrator.
- A Guide in the sidebar: short topics with pictures for common tasks and problems,
  such as using this computer's microphone in a call on the other one.

### Changed

- Settings no longer says that another device never types into the lock screen. On KDE
  Plasma, Hyprland, sway and Xfce it could.

### Fixed

- The app did not start on a PC without Microsoft's Visual C++ runtime, such as a
  freshly installed Windows.
- Pages, dialogs, menus and the sidebar show a scroll bar when not everything fits.
- A Windows screen saver that asks for the password kept other computers out. Taking
  control or **Wake** now ends it, and the lock screen comes.
- On sway, Hyprland and similar desktops the display could go dark during a stream or
  while the computer was controlled.
- The pointer could not cross to a Mac whose displays sleep, if macOS then lists no
  screen. Not tested on a Mac.
- A Mac's lock screen could refuse a password typed from another computer. Not tested
  on a Mac.

## [0.4.0] - 2026-12-22

Linux gets most of what Windows and macOS have. It was tried on GNOME, KDE Plasma,
Hyprland, sway and Xfce in virtual machines, not yet on a real Linux computer.
Showing screens to or from Linux has not run between two computers yet.

### Added

- Linux computers can control the others, over the edge of the screen or a
  picture of the other computer, on GNOME 45, KDE Plasma 6.1 or later, Hyprland,
  sway and similar desktops, and in X11 sessions. GNOME and KDE ask for
  permission when you choose the side.
- The shared clipboard on Linux: text, formatted text, images and files.
- X11 sessions show screens of other computers, let others view theirs, and place
  app windows for contexts. Tried on Xfce only.
- Hyprland and sway 1.12 or later can use another computer's monitor as an extra
  one.
- Packages for Fedora and openSUSE (`.rpm`) and for Arch (`.pkg.tar.zst`).
- Quit at the end of Settings, for desktops without a tray.

### Changed

- "Control other devices from this keyboard and mouse" is on by default on Linux
  too.
- Linux computers with an AMD or Intel GPU offer to show screens of other
  computers. This has not run on such a GPU yet.

### Fixed

- Hyprland could not be controlled where its desktop portal was installed.
- After GNOME locked its screen, that computer could not be controlled until the
  app was started again.
- On a controlled KDE Plasma, Shift sometimes stayed held after the emergency
  hotkey.

## [0.3.0] - 2026-12-22

The app has a new window with themes, and the clipboard now carries images,
formatted text and files. Install this version on each computer: the new
clipboard and several fixes need it on both ends. The new window has been
tested only with drawn pictures and simulated input, not yet on a real
desktop, and the new clipboard not yet between two computers.

### Added

- Settings > Appearance: dark, light or following the system, with 19 themes,
  colors of your own, import and export, and settings for fonts, text size,
  spacing, corners, zoom and animations.
- The shared clipboard carries formatted text, images such as screenshots, and
  files, in both directions on Windows and macOS. Copied files may be 200 MB
  together and need "Send files here" allowed on the receiving computer.
  Folders are not shared.
- A Clipboard page: files on their way with progress and Cancel, the last 100
  files sent and received, and the last 50 copies, to copy again. The copies
  are kept in memory only and never include what a password manager marks as
  private.
- Undo after placing a device on the Arrangement page, and Revoke access on
  the Displays page for a screen of this computer that another one sees.
- The app follows the system's settings for reduced motion and high contrast.

### Changed

- The window has a new design. Devices shows what runs with a device now and,
  separately, what it may do here. The sidebar always shows the emergency
  release keys.
- A switch for access or sound stays dimmed until the change is confirmed, and
  messages about things that went well no longer move the page.
- "Control other devices from this keyboard and mouse" is on by default on
  Windows and macOS, except where a setting was changed before while it was
  off. A Mac asks for Input Monitoring and Accessibility at the next start.
- Opening the app opens its window. "Start when I sign in" still starts it only
  in the tray. After going back to 0.2.0, turn that switch off and on again, or
  the app does not start at sign-in.
- A Mac no longer plays its sound on its own speakers while another computer
  plays it. Needs this version on the Mac.

### Fixed

- Choppy sound from another computer. Needs this version on the computer that
  plays the sound.
- "Send a file…" ends with "Sent" or the reason it failed, instead of a message
  that never went away.
- A file waiting for a lost connection is sent again instead of being shown as
  not sent. Needs this version on both computers.
- Windows: the right Shift key works on the computer being controlled. Needs
  this version on the Windows computer.
- After an update the app's window comes back instead of only the tray icon.
- Windows: the taskbar, the title bar and the shortcuts show the app's icon.
- Windows and Linux: the tray icon is simpler and sharp at any scaling.
- macOS: opening the app again shows its window and no longer adds a second
  Dock icon, and the app's icon is no longer noise at small sizes.
- Every page opens at its top and has the same width.

## [0.2.0] - 2026-12-22

Paired computers can now play each other's sound, send each other files, and
save and switch whole setups together. Install this version on each of them:
the new features need it on both ends. Most of what is new has run only in
tests so far, not between two real computers. Going back to 0.1.1 afterwards
needs a new identity and pairing every device again (see Changed).

### Added

- Sound: play another computer's sound or its microphone here, from the new
  Sound page or the tray, with a volume and mute for each. The computer being
  heard must allow it first. Sending a computer's own sound needs Windows 11
  or macOS 14.2 or newer.
- A virtual microphone on macOS and Linux that other apps can pick as their
  input. On a Mac, install it from the Sound page; macOS asks for an
  administrator. Windows does not offer one.
- File transfer: "Send a file…" on a device in the app or in the tray. The
  receiving computer must allow it first with "Send files here". It saves
  into Downloads and takes files up to 4 GB, both changeable in Settings, and
  never opens or overwrites a file.
- Contexts: save the current setup of the connected devices under a name and
  switch between setups from the Contexts page or the tray. Each device must
  allow the others to switch it. A context can also open apps, place their
  windows, switch a monitor's input and hold notifications, where the system
  allows it.
- Macs, and Linux PCs with an NVIDIA GPU on Wayland, can show the screens of
  paired devices.
- Linux: sway, Hyprland and other wlroots desktops can be controlled, and
  contexts can place app windows on sway, Hyprland and KDE Plasma 6.
- Media keys can act on the controlled device: turn on "Media keys" on
  the Key maps page.
- When a device's identity key is lost or cannot be read, the app says so and
  offers to make a new identity. `wsf identity reset` does the same in a
  terminal.

### Changed

- The identity key moves into the system's protected storage: Windows data
  protection, the macOS login keychain or the Linux desktop's keyring.
  Pairings stay. Version 0.1.1 and older cannot start after the move; to go
  back, run `wsf identity reset --yes` with this version first, then pair
  every device again.
- A new app icon.
- Showing a device on a monitor now asks for the monitor's full size in
  pixels, which is sharper on scaled and Retina displays.
- Linux: the computer stays awake while it shows or sends a display or is
  controlled, as on Windows and macOS, and with an NVIDIA GPU the picture it
  sends recovers better from lost data.

### Fixed

- Windows: the programs close at once. In a rare case one could stay stuck
  while closing and block an update.
- Windows: the first picture of a display could be lost when the PC was busy,
  and a damaged picture could show an older one.
- Opening a display no longer waits while another display's window opens.

## [0.1.1] - 2026-12-19

The first version that updates itself. Install it by hand once; later
versions install from the app's Settings page or with `wsf update`.

### Added

- Updates: `wsf update` and Check for updates on the app's Settings page say
  whether a newer release exists and install it after you agree, checking
  that the release signed the file. They contact GitHub only when asked. A
  `.deb` install shows the apt command instead. An archive updates itself
  only in the folder it was unpacked into.

### Changed

- The Mac app is signed with the project's own certificate, so that macOS
  can keep its Screen Recording, Accessibility and Input Monitoring
  permissions across later updates. Because the signature changes, allow
  these permissions once more after installing this version.

## [0.1.0] - 2026-12-18

The first release of Workstation Fabric: pair computers on the same network,
control one with another's keyboard and mouse, show a computer's screens on
another's monitors and share the clipboard, from a tray app or the command
line. Much of it has run only in tests or on one PC and one Mac; the
repository's progress document lists what was seen working. Nothing is signed
by a publisher yet, so Windows and macOS ask before the first start.

### Added

- Pairing over the local network by comparing a six-digit code, with
  encrypted, mutually authenticated connections that reconnect on their own.
- Keyboard and mouse control of a paired computer placed beside a monitor
  edge, with its own permission per computer, an emergency hotkey
  (Ctrl+Alt+Shift+F12, on a Mac Control+Option+Shift+F12), and held keys
  always released when control ends.
- Key maps for controlling a Mac from a PC: swapped modifiers and the Mac's
  F-key functions, off by default.
- Remote displays: a paired computer's screen, or a new virtual display it
  creates, shown on a local monitor and controlled through the picture.
  Sources on macOS, Windows and Linux (Wayland); the viewer on Windows.
- A shared clipboard for plain text, off by default, that never sends text
  apps mark as private.
- The app: a tray or menu bar icon and a window to pair devices, set
  permissions, arrange monitors, show displays, edit key maps, read
  diagnostics and change settings, among them Start when I sign in.
- A background service that keeps connections running after the window
  closes, and the `wsf` command-line tool.
- Installers: a per-user setup for Windows, a `.deb` and an AppImage for
  Linux, a disk image for Macs with Apple silicon, and the command-line tool
  alone for ARM Linux.
