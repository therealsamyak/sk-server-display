import subprocess, time
from pathlib import Path
from session import start_qa_session, start_app, stop_process
s = start_qa_session("p", 1920, 1080)
out = Path("desktop-screenshots"); out.mkdir(exist_ok=True)
app = Path("target/debug/server-status-display").resolve()
def write(c, hidden):
    c.write_text('[[host]]\nname = "Probe"\nsource = "local"\n[window]\nhide_app_icon = %s\n' % str(hidden).lower())
def bars(name):
    image = out / f"{name}.png"; s.capture(image)
    def mean(crop): return round(float(subprocess.check_output(["magick", str(image), "-colorspace", "Gray", "-crop", crop, "+repage", "-format", "%[fx:mean]", "info:"], text=True)), 2)
    return "menu" if mean("300x20+1100+5") > 0.5 else "-", "dock" if mean("1000x60+460+1010") > 0.25 else "-"
def run(strategy, start, steps):
    name = f"{strategy}{'-hidden' if start else ''}"
    c = Path(f"{name}.toml").resolve(); write(c, start)
    a = start_app(app, c, s, env_overrides={"QA_STRATEGY": strategy}, log=Path(f"{name}.log"))
    time.sleep(4); print("== strategy", name, "start", bars(f"{name}-start"), "icon", s.app_icon_shown(a), flush=True)
    for index, hidden in enumerate(steps):
        write(c, hidden); time.sleep(6)
        print(hidden, bars(f"{name}-{index}-{hidden}"), "icon", s.app_icon_shown(a), flush=True)
    stop_process(a)
    print("\n".join(l for l in Path(f"{name}.log").read_text().splitlines() if "probe " in l or "rror" in l)[-500:], flush=True)
    time.sleep(1)
for strategy in "ACF0": run(strategy, False, (True, False))
for strategy in "0EAF": run(strategy, True, (False,))
