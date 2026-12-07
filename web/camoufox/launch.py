#!/opt/camoufox/bin/python
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
"""Start Camoufox for a Fury web-mode environment (web/README.md).

First start: draw a machine for the OS and locale env.json names, and keep it
in /config/fury/identity.json. Every start after that reuses it, so the
environment is the same device every time it opens. Only what depends on the
exit (timezone, position, the WebRTC address) is taken from env.json again,
because the agent resolves it from the proxy at every start.

The browser is restarted when it is closed: the desktop has no other way to
bring it back.
"""

import importlib.metadata
import json
import os
import shutil
import socket
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

os.environ.setdefault('XDG_CACHE_HOME', '/opt/fury-cache')

ENV_FILE = Path('/fury/env.json')
STATE = Path('/config/fury')
IDENTITY = STATE / 'identity.json'
FONTS_CONF = STATE / 'fonts.conf'
LOG = STATE / 'launch.log'
PROFILE = Path('/config/profile')
RELAY = ('127.0.0.1', 8080)
# camoufox.utils.get_env_vars splits the config the same way on Linux.
CHUNK = 32767

EXIT_KEYS = (
    'timezone',
    'geolocation:latitude',
    'geolocation:longitude',
    'webrtc:ipv4',
    'webrtc:ipv6',
)

# Everything goes to the relay; nothing resolves or connects on its own. The
# namespace's firewall refuses the browser anything else anyway, so these
# prefs are what makes pages load, not what keeps them in.
NETWORK_PREFS = {
    'network.proxy.type': 1,
    'network.proxy.http': RELAY[0],
    'network.proxy.http_port': RELAY[1],
    'network.proxy.ssl': RELAY[0],
    'network.proxy.ssl_port': RELAY[1],
    'network.proxy.share_proxy_settings': True,
    'network.proxy.no_proxies_on': '',
    # Pages asking for localhost go to the relay too, which refuses local
    # targets, rather than to the desktop's own services in this namespace.
    'network.proxy.allow_hijacking_localhost': True,
    'network.proxy.socks_remote_dns': True,
    'network.trr.mode': 5,
    'network.dns.disablePrefetch': True,
    'network.predictor.enabled': False,
    'network.prefetch-next': False,
    'browser.shell.checkDefaultBrowser': False,
    'browser.startup.page': 3,
    'app.update.auto': False,
}


def log(msg: str) -> None:
    line = f'{datetime.now(timezone.utc).isoformat(timespec="seconds")} {msg}'
    print(line, flush=True)
    try:
        STATE.mkdir(parents=True, exist_ok=True)
        with LOG.open('a') as f:
            f.write(line + '\n')
    except OSError:
        pass


def exit_config(env: dict) -> dict:
    cfg = {'timezone': env['timezone']}
    loc = env.get('location')
    if loc:
        lat, lng = (float(x) for x in loc.split(','))
        cfg['geolocation:latitude'] = lat
        cfg['geolocation:longitude'] = lng
    ip = env.get('exit_ip')
    if ip:
        cfg['webrtc:ipv6' if ':' in ip else 'webrtc:ipv4'] = ip
    return cfg


def draw(env: dict) -> dict:
    """A new machine for this environment, kept from now on."""
    from camoufox.utils import launch_options

    from camoufox.fingerprints import Screen

    before = dict(os.environ)
    opts = launch_options(
        os=env['os'],
        locale=env['locale'],
        headless=False,
        # Without a bound Camoufox fits the screen to the display it finds,
        # which here is the desktop's start-up size (1024x768) or whatever the
        # first viewer's window was. The desktop is set to the drawn size at
        # every start instead (set_display), so any common desktop size fits.
        screen=Screen(min_width=1280, min_height=720, max_width=2560, max_height=1440),
        config=exit_config(env),
        i_know_what_im_doing=True,
    )
    # launch_options returns this process's whole environment with its own
    # variables added. Only the added ones are the identity's.
    added = {k: v for k, v in opts['env'].items() if before.get(k) != v}
    chunks = sorted((int(k.rsplit('_', 1)[1]), v) for k, v in added.items() if k.startswith('CAMOU_CONFIG_'))
    config = json.loads(''.join(v for _, v in chunks))
    extra = {k: str(v) for k, v in added.items() if not k.startswith(('CAMOU_CONFIG_', 'CAMOU_PREFS_'))}
    fonts = extra.pop('FONTCONFIG_FILE', None)
    if fonts:
        # The generated file is named after its font list and lives in the
        # cache; a copy here keeps the list if the cache is ever rebuilt.
        shutil.copyfile(fonts, FONTS_CONF)
    for k in EXIT_KEYS:
        config.pop(k, None)
    identity = {
        'version': 1,
        'drawn_at': datetime.now(timezone.utc).isoformat(timespec='seconds'),
        'os': env['os'],
        'locale': env['locale'],
        'camoufox': importlib.metadata.version('camoufox'),
        'executable_path': opts['executable_path'],
        'args': list(opts.get('args') or []),
        'config': config,
        'prefs': opts.get('firefox_user_prefs') or {},
        'env': extra,
        'fonts': bool(fonts),
    }
    tmp = IDENTITY.with_suffix('.tmp')
    tmp.write_text(json.dumps(identity, indent=1, ensure_ascii=False))
    tmp.replace(IDENTITY)
    log(f'drew a {env["os"]} machine: {config.get("navigator.userAgent")} / {config.get("webGl:renderer")}')
    return identity


def load_identity(env: dict) -> dict:
    if IDENTITY.exists():
        identity = json.loads(IDENTITY.read_text())
        if identity['os'] != env['os']:
            raise SystemExit(f'identity.json is a {identity["os"]} machine and env.json asks for {env["os"]}')
        return identity
    return draw(env)


def apply_canvas_mode(prefs: dict, mode: str) -> None:
    """How canvas and WebGL readback answer (web/README.md, "Canvas").

    firefox: as stock Firefox 151 and later in every normal window
    (EfficientCanvasRandomization): the real drawing with a little noise keyed
    to the browsing session and the site, so one page reads the same image
    twice and the next start reads another.
    random: Camoufox's cover for an identity on another OS -- readback returns
    random data, as privacy.resistFingerprinting does in Tor Browser.
    """
    from camoufox.host_rendering import BASELINE_OVERRIDES_PREF, CANVAS_PLACEHOLDER_TARGETS

    kept = [o for o in str(prefs.get(BASELINE_OVERRIDES_PREF) or '').split(',') if o and o not in CANVAS_PLACEHOLDER_TARGETS]
    if mode == 'random':
        kept += CANVAS_PLACEHOLDER_TARGETS
    elif mode != 'firefox':
        raise SystemExit(f'env.json names canvas mode {mode!r}; firefox or random')
    prefs[BASELINE_OVERRIDES_PREF] = ','.join(kept)


def set_display(width: int, height: int) -> None:
    """Size the desktop to the drawn screen. The desktop refuses viewers'
    resize requests (the image's Xvnc flags), so it stays this size and every
    device sees the same screen, scaled."""
    mode = f'{width}x{height}'
    if subprocess.run(['xrandr', '-s', mode], capture_output=True).returncode == 0:
        return
    out = subprocess.run(['xrandr'], capture_output=True, text=True).stdout
    output = next((line.split()[0] for line in out.splitlines() if ' connected' in line), 'VNC-0')
    w, h = str(width), str(height)
    # Xvnc has no timings to honour; the modeline only names the size.
    subprocess.run(['xrandr', '--newmode', mode, '60', w, w, w, w, h, h, h, h], capture_output=True)
    subprocess.run(['xrandr', '--addmode', output, mode], capture_output=True)
    r = subprocess.run(['xrandr', '--output', output, '--mode', mode], capture_output=True, text=True)
    if r.returncode != 0:
        log(f'could not size the desktop to {mode}: {r.stderr.strip()}')


def chunked(prefix: str, data: str) -> dict:
    return {f'{prefix}_{i // CHUNK + 1}': data[i : i + CHUNK] for i in range(0, len(data), CHUNK)}


def wait_for_relay(seconds: float = 30) -> None:
    deadline = time.monotonic() + seconds
    while True:
        try:
            with socket.create_connection(RELAY, timeout=1):
                return
        except OSError:
            if time.monotonic() > deadline:
                raise SystemExit(f'the relay at {RELAY[0]}:{RELAY[1]} does not answer')
            time.sleep(0.5)


def prepare() -> tuple[dict, dict, dict, dict]:
    """env.json, the kept identity, and the child environment and prefs the
    browser starts with."""
    env = json.loads(ENV_FILE.read_text())
    STATE.mkdir(parents=True, exist_ok=True)
    PROFILE.mkdir(parents=True, exist_ok=True)
    identity = load_identity(env)

    exe = identity['executable_path']
    if not Path(exe).exists():
        # Not redrawn: a new draw would be a different machine behind the
        # same accounts. The image has to bring the version back.
        raise SystemExit(
            f'this environment was drawn with Camoufox {identity["camoufox"]} at {exe}, '
            f'which this image does not have ({importlib.metadata.version("camoufox")})'
        )

    from camoufox.utils import get_pref_env_vars

    config = dict(identity['config'])
    config.update(exit_config(env))
    prefs = {**identity['prefs'], **NETWORK_PREFS}
    apply_canvas_mode(prefs, env.get('canvas', 'firefox'))

    child_env = {k: v for k, v in os.environ.items() if not k.startswith(('CAMOU_CONFIG_', 'CAMOU_PREFS_'))}
    child_env.update(identity['env'])
    if identity.get('fonts'):
        child_env['FONTCONFIG_FILE'] = str(FONTS_CONF)
    child_env.update(chunked('CAMOU_CONFIG', json.dumps(config, ensure_ascii=False, separators=(',', ':'))))
    child_env.update(get_pref_env_vars(prefs))
    return env, identity, child_env, prefs


def run_once(first: bool = True) -> int:
    """`first`: the container's first launch, the one that opens the start
    pages. A browser started again after it was closed restores its session,
    and the pages would be added to it every time."""
    env, identity, child_env, _ = prepare()
    cfg = identity['config']
    if cfg.get('screen.width') and cfg.get('screen.height'):
        set_display(int(cfg['screen.width']), int(cfg['screen.height']))
    wait_for_relay()
    log(f'starting: exit {env.get("exit_ip")} {env.get("country")} {env["timezone"]}')
    # Firefox's remote stays on so `--open` can hand pages to this browser;
    # it answers only on this container's display, for this profile.
    cmd = [identity['executable_path'], '-profile', str(PROFILE), *identity['args']]
    if first:
        cmd += [u for u in env.get('start_urls') or [] if u.startswith(('http://', 'https://'))]
    return subprocess.run(cmd, env=child_env).returncode


# What a page sees, read the way a fingerprinting script reads it. The canvas,
# WebGL and audio values are hashed so two runs compare at a glance.
CHECK_JS = """async () => {
  const hex = async (s) => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',
    new TextEncoder().encode(s)))).slice(0, 8).map(b => b.toString(16).padStart(2, '0')).join('');
  const c = document.createElement('canvas'); c.width = 240; c.height = 60;
  const x = c.getContext('2d');
  x.textBaseline = 'top'; x.font = '16px Arial'; x.fillStyle = '#f60'; x.fillRect(100, 1, 62, 20);
  x.fillStyle = '#069'; x.fillText('Fury fingerprint, 1.0 \\u{1F600}', 2, 15);
  x.fillStyle = 'rgba(102, 204, 0, 0.7)'; x.fillText('Fury fingerprint, 1.0', 4, 30);
  const canvas = await hex(c.toDataURL());
  const gl = document.createElement('canvas').getContext('webgl');
  const dbg = gl && gl.getExtension('WEBGL_debug_renderer_info');
  let webglImage = null;
  if (gl) {
    gl.clearColor(0.2, 0.4, 0.6, 1); gl.clear(gl.COLOR_BUFFER_BIT);
    const px = new Uint8Array(4 * 16); gl.readPixels(0, 0, 4, 4, gl.RGBA, gl.UNSIGNED_BYTE, px);
    webglImage = await hex(px.join(','));
  }
  let audio = null;
  try {
    const ac = new OfflineAudioContext(1, 5000, 44100);
    const o = ac.createOscillator(); o.type = 'triangle'; o.frequency.value = 10000;
    const k = ac.createDynamicsCompressor();
    o.connect(k); k.connect(ac.destination); o.start(0);
    const buf = await ac.startRendering();
    audio = buf.getChannelData(0).slice(4500, 5000).reduce((a, b) => a + Math.abs(b), 0);
  } catch (e) { audio = String(e); }
  const r = document.createElement('span'); r.textContent = 'Fury rects'; r.style.font = '13px serif';
  document.body.appendChild(r); const rect = r.getBoundingClientRect(); r.remove();
  return {
    timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    utcOffsetMinutes: -new Date().getTimezoneOffset(),
    languages: navigator.languages, userAgent: navigator.userAgent, platform: navigator.platform,
    cores: navigator.hardwareConcurrency, memory: navigator.deviceMemory ?? null,
    screen: [screen.width, screen.height, screen.colorDepth, devicePixelRatio],
    webglVendor: dbg ? gl.getParameter(dbg.UNMASKED_VENDOR_WEBGL) : null,
    webglRenderer: dbg ? gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL) : null,
    canvas, webglImage, audio, rect: [rect.width, rect.height],
  };
}"""


def check(url: str) -> int:
    """Start a second, headless copy of this environment's browser on a
    throwaway profile, open `url` through the relay and print what the page
    sees. The running browser and its profile are not touched."""
    from playwright.sync_api import sync_playwright

    env, identity, child_env, prefs = prepare()
    wait_for_relay()
    with sync_playwright() as p:
        browser = p.firefox.launch(
            executable_path=identity['executable_path'],
            args=identity['args'],
            env=child_env,
            firefox_user_prefs=prefs,
            headless=True,
        )
        try:
            page = browser.new_page()
            page.goto(url, wait_until='domcontentloaded', timeout=45_000)
            # In the page's own world, where a fingerprinting script runs:
            # Camoufox keeps Playwright's evaluate in an isolated one.
            page.add_script_tag(
                content=f'({CHECK_JS})().then(r => fetch("https://api.ipify.org?format=json")'
                '.then(x => x.json()).then(j => ({...r, exitIp: j.ip})))'
                '.catch(e => ({error: String(e)}))'
                '.then(r => { document.documentElement.dataset.fury = JSON.stringify(r); });'
            )
            page.wait_for_selector('html[data-fury]', state='attached', timeout=30_000)
            seen = json.loads(page.get_attribute('html', 'data-fury'))
        finally:
            browser.close()
    seen['envJson'] = {k: env.get(k) for k in ('os', 'locale', 'exit_ip', 'country', 'timezone')}
    print(json.dumps(seen, indent=1, ensure_ascii=False))
    return 0


def browser_pid(exe: str) -> int | None:
    """The running browser's main process for this profile, if there is one."""
    for d in Path('/proc').iterdir():
        if not d.name.isdigit():
            continue
        try:
            args = (d / 'cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        if args[0] == exe.encode() and str(PROFILE).encode() in args and b'-contentproc' not in args:
            return int(d.name)
    return None


def open_pages(urls: list[str]) -> int:
    """Open pages as new tabs of the running browser, through Firefox's own
    remote: a second process on the same profile hands them over and exits.
    With no browser running it would become the browser itself, next to the
    one the loop is about to start, so that case is refused instead."""
    if not IDENTITY.exists():
        raise SystemExit('this environment has not started its browser yet')
    _, identity, child_env, _ = prepare()
    exe = identity['executable_path']
    if browser_pid(exe) is None:
        raise SystemExit('the browser is not running; it comes back on its own a few seconds after it is closed')
    for u in urls:
        if not u.startswith(('http://', 'https://')):
            raise SystemExit(f'{u}: only http and https pages')
        r = subprocess.run(
            [exe, '-profile', str(PROFILE), '--new-tab', u], env=child_env, capture_output=True, text=True, timeout=30
        )
        if r.returncode != 0:
            raise SystemExit(f'the browser did not take {u}: {r.stderr.strip()[-300:]}')
    log(f'opened {len(urls)} page(s) on request')
    print(json.dumps({'opened': len(urls)}))
    return 0


def main() -> int:
    if '--open' in sys.argv:
        i = sys.argv.index('--open')
        return open_pages(sys.argv[i + 1 :])
    if '--check' in sys.argv:
        i = sys.argv.index('--check')
        url = sys.argv[i + 1] if i + 1 < len(sys.argv) else 'https://example.com/'
        return check(url)
    if '--loop' not in sys.argv:
        return run_once()
    first = True
    while True:
        try:
            code = run_once(first)
            first = False
            log(f'browser exited ({code}); starting it again')
            time.sleep(2)
        except SystemExit as e:
            log(f'not starting: {e}')
            time.sleep(15)
        except Exception as e:  # noqa: BLE001 -- the loop must survive to report
            log(f'not starting: {type(e).__name__}: {e}')
            time.sleep(15)


if __name__ == '__main__':
    sys.exit(main())
