# Use T3 Code in the dashboard

The **T3 Code** button opens the full T3 Code interface in a window inside the dashboard, with your own projects and threads. It works on Linux and macOS.

You need [T3 Code](https://t3.codes/) on the same computer:

1. Install the T3 Code desktop app and the `t3` command, and start the app once.
2. Open a browser tab in T3 Code once, so it installs its browser. On Linux, `t3 browser setup` installs missing system libraries.
3. In the dashboard, select **T3 Code**.

Drag the title bar to move the window, and drag its lower right corner to resize it. Double-click the title bar or select **Maximize** to fill the dashboard. While T3 Code has focus, it gets all keys except **F11** and **Ctrl+Q** or **Command+Q**.

If T3 Code is not running, the dashboard opens its desktop app and waits for it. A fullscreen dashboard covers the window of the app. Keep that window open or minimized, because closing it also stops the T3 Code server on Linux. The app stays open after you close T3 Code in the dashboard or quit the dashboard.

**Use this on a trusted display.** Anyone who can use the dashboard can then use T3 Code as you.

## How it works

The display includes no browser and no copy of T3 Code. It opens the interface of the running T3 Code server in the headless Chrome that T3 Code installed, draws the frames with GPUI, and sends back your input. T3 Code updates need no update of the display.

The first start signs in with `t3 auth pairing create`. T3 Code then lists the session as **Server Status Display**, and you can revoke it there. The sign-in is in `server-status-display/t3-code-browser` in your local data folder.

## Limits

- Paste images into a message. The file picker and file drops do not work.
- Web links open in your default browser.
