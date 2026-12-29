# Use T3 Code in a native window

Install the official [T3 Code CLI](https://t3.codes/) on the display computer and check that `t3 --version` works. Configure a coding provider supported by T3. The display looks for `t3` on PATH, then in `~/.local/bin` and `~/.t3/bin`. It downloads no software.

**Use this on a trusted display.** Anyone with access to the dashboard can open the workspace and ask the configured coding agent to run commands as your user.

1. Reveal the top-right toolbar and select **T3 Code**. The dashboard leaves fullscreen so it won't cover the new window. Resize or maximize the window as usual.
2. Choose **Open folder** and select a project. Select an existing thread or **New thread**.
3. Type a message and press **Enter** or select **Send**. For a new thread, select **Project default** to enter a provider ID and model ID. Leave both blank to use the project settings. Select **Copy** beside a reply to copy its text.
4. **Threads** toggles the sidebar. **Refresh** reloads the list. **Settle** marks the selected thread as settled. Sending a new message reactivates it.

Select **T3 Code** again to focus the window. Closing the coding window keeps the local server running. Quit the display to stop it. Finish active tasks before quitting. Press **F11** in the dashboard to return to fullscreen.

## How it works

GPUI draws both windows. The display starts the installed `t3 serve` process on loopback only and uses the CLI's project and thread commands. It requires no Electron runtime, browser, web view, or fork of T3. Updates to the CLI are independent of display releases.

Projects and threads persist in `server-status-display/t3-server` under the operating system’s local data folder. This is a separate T3 environment so the desktop app can run at the same time. Its history won't appear here. Reopen the same project folder to see its threads. The existing AI Usage card and pairing settings are independent.

This first native client is for text conversations. It shows the latest 100 messages and refreshes active threads every five seconds. It doesn't reproduce the desktop app's integrated terminal, diffs, approval controls, attachments, or provider sign-in.

[Try the six window concepts](t3-designs.html) in a browser. They use mock data. Only the toolbar launch and separate resizable window are implemented in the app.
