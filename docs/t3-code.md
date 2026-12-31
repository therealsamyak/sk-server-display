# Use T3 Code in the dashboard

The **T3 Code** button to the left of **Settings** shows when T3 Code is on this computer. It opens the full T3 Code interface in a window inside the dashboard, with your own projects and threads. It works on Windows, macOS and Linux.

You need [T3 Code](https://t3.codes/) on the same computer:

1. Install the T3 Code desktop app and the `t3` command, and start the app once.
2. Windows needs no other browser, because it has Microsoft Edge. On macOS and Linux, install Google Chrome or open a browser tab in T3 Code once, which installs a headless Chrome.
3. In the dashboard, select **T3 Code**.

Drag the title bar to move the window, and drag its lower right corner to resize it. Double-click the title bar or select **Maximize** to fill the dashboard. While T3 Code has focus, it gets all keys except **F11** and **Ctrl+Q** or **Command+Q**.

If T3 Code is not running, the dashboard opens its desktop app in the background and waits for it. On Windows its window is minimized, and on macOS it is hidden. On Linux a fullscreen dashboard covers it. On Windows and Linux, closing that window also stops the T3 Code server. The app stays open after you close T3 Code in the dashboard or quit the dashboard.

**Close** hides T3 Code and keeps it ready for 3 minutes, so it opens again at once. After that, or when you quit the dashboard, its browser stops.

**Use this on a trusted display.** Anyone who can use the dashboard can then use T3 Code as you.

## How it works

The display includes no browser and no copy of T3 Code. It opens the interface of the running T3 Code server in a headless Chrome, draws the frames with GPUI, and sends back your input. T3 Code updates need no update of the display.

The display prefers the headless Chrome that T3 Code installed, and else starts the installed Edge or Chrome without a window. It uses a profile of its own, so your browser data stays separate.

The window shows its own loading view until the interface is ready. A small script in the page looks for the message field, or for other controls that stay the same for a short time, such as those of an error page. After 6 seconds the window shows whatever the page has. The dashboard logs the time of each step with `RUST_LOG=server_status_display::t3_code=debug`.

Closing the window stops the frame stream immediately. After 10 seconds the dashboard asks Chrome to pause the tab if it has finished opening. The tab keeps its memory and resumes when you reopen it. Browser-side work such as timers and uploads may pause until then. The T3 Code server and its running agents continue independently.

The first start signs in with `t3 auth pairing create`. T3 Code then lists the session as **Server Status Display**, and you can revoke it there. The sign-in is in `server-status-display/t3-code-browser` in your local data folder.

## Limits

- A drag selects text in T3 Code, also with a finger, so touch does not scroll there. Use the wheel or a touchpad.
- Web links open in your default browser.
- Pages that T3 Code embeds, such as HTML previews, cannot open links or copy text to your clipboard.
- On Linux, a fullscreen dashboard becomes a window while a file dialog is open, and then returns to fullscreen.
