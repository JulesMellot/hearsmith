# Hearsmith — English
# Keep sentences short and human: the reader is not a technician.

## Language

# Name of this language, written in this language. Shown in the language picker.
language-name = English
language-title = Language
language-instruction = Choose the language of Hearsmith.
language-follow-system = Same as Windows

## Formatting

number-decimal-separator = .
number-group-separator = ,
# Variables: $day, $month (2 digits), $year
format-date = { $year }-{ $month }-{ $day }
list-separator = {", "}
# Variables: $first (all items but the last, already joined), $last
list-and = { $first } and { $last }
unit-khz = { $value } kHz
unit-kbps = { $value } kbps
unit-ms = { $value } ms

## Tray icon and menu

app-name = Hearsmith
tray-tooltip-ok = Hearsmith: everything sounds right
tray-tooltip-pending = { $count ->
    [one] Hearsmith: 1 thing can be improved
   *[other] Hearsmith: { $count } things can be improved
}
menu-open = Open Hearsmith
menu-check-updates = Check for updates
menu-auto-updates = Check for updates automatically
menu-start-with-windows = Start with Windows
menu-language = Language…
menu-quit = Quit

## Overview window

overview-all-good = Everything sounds right.
overview-pending = { $count ->
    [one] 1 thing can be improved.
   *[other] { $count } things can be improved.
}
overview-no-devices = No speakers, headphones or TV found yet. Hearsmith will let you know as soon as one shows up.
overview-instruction = Pick a device to see what's going on.
overview-status-ok = Sounds right
overview-status-improvement = Can be improved
overview-status-problem = Needs attention
button-close = Close

## Device window

device-manage = Let Hearsmith watch this device
button-fix = Fix it
button-not-now = Not now
button-no-thanks = No thanks
button-no-thanks-note = Hearsmith won't suggest this again for this device.
button-undo = Put it back as it was
button-undo-note = Undo every change Hearsmith made for this device.
details-show = Details
details-hide = Hide details

## Findings: one sentence each
# Variables: $device (device name), $apps (list of apps), $format (format name)

finding-hdmi-all-good = { $device } is set up properly.
finding-hdmi-stereo-only = { $device } plays sound in stereo. Nothing to improve here.
finding-hdmi-unknown-sink = Hearsmith couldn't find out what { $device } can do. Turn it on and Hearsmith will check again.
finding-atmos-available = { $device } supports Dolby Atmos. Install the free Dolby Access app to turn it on?
finding-atmos-ready = { $device } is ready for Dolby Atmos.
finding-dtsx-available = { $device } supports DTS:X. Install the free DTS Sound Unbound app to turn it on?
finding-dtsx-ready = { $device } is ready for DTS:X.
finding-format-refused = { $device } supports { $format }, but Windows can't send it. Check the cable, and in the TV or receiver settings set audio output to “Auto”, “Bitstream” or “Passthrough”.
finding-handsfree-active = { $device } switched to phone quality because { $apps } is using its microphone.
finding-handsfree-blocked = { $device } always stays in high quality. Its microphone doesn't work over Bluetooth.
finding-bt-all-good = { $device } plays in high quality.

## Proposals: the button and a one-line explanation

proposal-install-dolby-access = Install Dolby Access
proposal-install-dolby-access-note = Free app from the Microsoft Store, made by Dolby.
proposal-install-dts-sound-unbound = Install DTS Sound Unbound
proposal-install-dts-sound-unbound-note = Free app from the Microsoft Store, made by DTS.
proposal-block-hands-free = Keep music in high quality
proposal-block-hands-free-note = The headset microphone will stop working over Bluetooth. You can undo this anytime.

confirm-handsfree-title = Keep { $device } in high quality?
confirm-handsfree-body = Its microphone will stop working over Bluetooth (calls, Discord, Teams…). Windows will ask for your permission.
confirm-continue = Continue
button-cancel = Cancel

## Progress and results

progress-installing = Installing { $app }…
progress-applying = Applying the fix…
progress-undoing = Putting things back…
result-done = Done!
result-undone = Everything is back as it was.
result-failed = That didn't work. Nothing was changed.
error-elevation-declined = Hearsmith needs your permission to change this setting. Nothing was changed.
error-winget-missing = The Microsoft Store installer isn't available on this PC. Install “App Installer” from the Microsoft Store, then try again.

## Guided steps (things Hearsmith can't do by itself)

guide-title = One last step
guide-dolby-access = Dolby Access is going to open. Choose “Home theater”, then follow its steps.
guide-dts-sound-unbound = DTS Sound Unbound is going to open. Choose “DTS:X for home theater”, then follow its steps.
guide-spatial = Then, in Sound settings, open { $device }, and under “Spatial sound” choose { $format }.
guide-open-app = Open { $app }
guide-open-sound-settings = Open Sound settings

## Notifications

notify-click = Click to see how to fix it.

## Details (technical, folded by default)
# Variables: $formats (list of format names), $channels, $address, $codec

details-announced = Announced by the device: { $formats }
details-accepted = Accepted by Windows: { $formats }
details-not-probed = Windows couldn't be asked (output busy or asleep).
details-no-edid = No EDID found for this output.
details-pcm-channels = Multichannel PCM: up to { $channels } channels
details-none = none
details-bt-address = Bluetooth address: { $address }
details-bt-handsfree-on = Hands-Free profile (HFP): on
details-bt-handsfree-off = Hands-Free profile (HFP): off
details-bt-handsfree-unknown = Hands-Free profile (HFP): unknown
details-bt-codec = Codec: { $codec }
details-bt-codec-unknown = Codec: not visible yet (needs the optional driver)
details-bt-mic-users = Microphone in use by: { $apps }

## Experimental driver (M3): one headset at a time, always undoable
# Variables: $device

a2dp-use = Use Hearsmith for this headset (experimental)
a2dp-use-note = Better codecs (LDAC, aptX HD, aptX). Test version: needs Windows test mode.
a2dp-stop = Stop using Hearsmith for this headset
a2dp-stop-note = Go back to the Windows Bluetooth driver.
a2dp-confirm-title = Try Hearsmith's Bluetooth driver on { $device }?
a2dp-confirm-body = This is an early test version. Hearsmith replaces the Windows driver for the music part of this headset only, to use better codecs. Your other devices are not touched. “Put it back as it was” restores the Windows driver at any time. Windows will ask for your permission.
a2dp-testmode-title = Windows test mode is needed first
a2dp-testmode-body = Test mode lets Windows load drivers that Microsoft hasn't signed, like this test version. Windows then shows “Test Mode” in a corner of the screen. You'll need to restart your PC.
a2dp-testmode-restart-title = Restart your PC
a2dp-testmode-restart = Then open Hearsmith again, and click “Use Hearsmith for this headset” once more.
a2dp-secure-boot-title = Secure Boot is on
a2dp-secure-boot = Windows refuses test mode while Secure Boot is on, so the experimental driver can't run on this PC. Nothing was changed.
a2dp-enabled = Done! { $device } now uses Hearsmith.
a2dp-enabled-note = Play some music: the codec appears under “Details”. If you hear nothing, choose the headset again in the Windows sound output list.
a2dp-disabled = { $device } uses the Windows Bluetooth driver again.
error-a2dp-package = This copy of Hearsmith doesn't include the experimental driver. Use an official release.
error-a2dp-failed = That didn't work. Make sure the headset is on and connected, then try again.

## Updates

update-title = Hearsmith update
update-available = Hearsmith { $version } is available.
update-available-note = Hearsmith will close, update and start again. It takes a few seconds.
update-install = Install the update
update-later = Later
update-skip = Skip this version
update-notes = What's new
update-up-to-date = Hearsmith is up to date (version { $version }).
update-check-failed = Couldn't check for updates. Check your internet connection and try again.
update-downloading = Downloading the update…
update-failed = The update couldn't be installed. Your current version still works.
update-notification = Hearsmith { $version } is available. Click to install it.
