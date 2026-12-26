# Virtual Commando · 08 · Bug log

Every fixed bug has an entry here: what the issue was, what caused it, how it was fixed, and how that was checked. The entry is part of the commit with the fix. Read it before you change something that broke before.

New entries go to the end of their section. A bug squash marathon has a section of its own, and other fixes go under the month. Use this form:

```markdown
### #12 · Title of the issue

- **Issue:** what went wrong, and for whom.
- **Cause:** why it happened.
- **Fix:** what changed, and any decision behind it.
- **Checked:** the tests, and what was tried in the running app.
- **Left for a person:** what could not be checked by the one who fixed it, with the steps. Leave the line out if there is nothing.
```

## Bug squash marathon before the first alpha (December 2026)

### Round 1: the open issues

### #59 · The app can crash when the mouse leaves the VM's screen

- **Issue:** The app crashed with a segmentation fault inside GTK when the pointer moved from the VM's screen down to the hint below it. The VMs kept running.
- **Cause:** When the pointer leaves the screen, the console gives the keyboard focus back. The console page reacted to that at once and made all labels of the hint again. But GTK was still telling the widgets about the pointer (`gtk_synthesize_crossing_events`). It walks up the parents of the label that the pointer goes to, and that label had none any more.
- **Fix:** After a change of the focus or of the captured input, the page updates the hint and the status bar only when GTK is done with the event, but before the next picture (`input_changed`). The other handlers for the pointer and the focus were read too. None of them removes widgets at once: the settings editor already waits before it makes a form again, and the VM cards only hide their button.
- **Checked:** A temporary widget test on Xvfb with openbox moved the real pointer with `xdotool` from the screen to the hint. The old code crashed at the first try, in the same way as in the issue (reading at 0x18). The new code survived 20 rounds. The hint was made visible by hand there, because the test had no VM. A permanent test without `xdotool` checks that both signals leave the hint alone until the event is over. It failed before the fix.
- **Left for a person:** On KDE Plasma (Wayland), run a VM and move the mouse from its screen to each part of the hint and back, about 20 times. The app must keep running, and the text of the hint must follow.
