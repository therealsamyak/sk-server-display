import os, subprocess, time
from pathlib import Path
from session import start_qa_session, start_app, stop_process
s = start_qa_session("p", 1920, 1080)
out = Path("desktop-screenshots"); out.mkdir(exist_ok=True)
app = Path("target/debug/server-status-display").resolve()
def write(c, hidden):
    c.write_text('[[host]]\nname = "Probe"\nsource = "local"\n[window]\nhide_app_icon = %s\n' % str(hidden).lower())
def front():
    a = subprocess.run(["lsappinfo", "front"], capture_output=True, text=True).stdout.strip()
    return subprocess.run(["lsappinfo", "info", "-only", "name", a], capture_output=True, text=True).stdout.strip()
for strategy in "01234":
    c = Path(f"c{strategy}.toml").resolve(); write(c, False)
    a = start_app(app, c, s, env_overrides={"QA_STRATEGY": strategy}, log=Path(f"a{strategy}.log"))
    time.sleep(2); print("== strategy", strategy, "start", front(), flush=True)
    for hidden in (True, False, True, False):
        write(c, hidden); seen = []
        for _ in range(9): time.sleep(0.5); seen.append(front().split("=")[-1])
        print(hidden, seen, flush=True)
        s.capture(out / f"{strategy}-{hidden}.png")
    stop_process(a)
