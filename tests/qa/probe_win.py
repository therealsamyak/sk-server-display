import subprocess, time
from pathlib import Path
from session import start_qa_session, start_app, stop_process
s = start_qa_session("p", 1920, 1080)
out = Path("desktop-screenshots"); out.mkdir(exist_ok=True)
SCRIPT = ("Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes;$root = [Windows.Automation.AutomationElement]::RootElement;"
"$class = [Windows.Automation.AutomationElement]::ClassNameProperty;"
"$bar = $root.FindFirst('Children', (New-Object Windows.Automation.PropertyCondition $class, 'Shell_TrayWnd'));"
"$bar.FindAll('Descendants', [Windows.Automation.Condition]::TrueCondition) | % { $_.Current.ClassName + ':' + $_.Current.Name }")
def names(): return [n for n in subprocess.run(["powershell.exe", "-NoProfile", "-Command", SCRIPT], capture_output=True, text=True).stdout.splitlines() if n.strip(": ")]
def write(c, hidden): c.write_text('[[host]]\nname = "Probe"\nsource = "local"\n[window]\nhide_app_icon = %s\n' % str(hidden).lower())
print("before", names(), flush=True)
c = Path("c.toml").resolve()
for windowed in (False, True):
    write(c, False)
    a = start_app(Path("target/debug/server-status-display.exe").resolve(), c, s, log=Path("a.log"), arguments=("--windowed",) if windowed else ())
    time.sleep(3); print("== windowed", windowed, "start", names(), flush=True)
    for hidden in (True, False):
        write(c, hidden)
        for wait in (1, 3, 6):
            time.sleep(wait); print(hidden, wait, [n for n in names() if "tatus" in n], flush=True)
        s.capture(out / f"{windowed}-{hidden}.png")
    print(Path("a.log").read_text()[-600:]); stop_process(a)
