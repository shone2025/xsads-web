#!/opt/fury-py/bin/python
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
"""Start fingerprint-chromium for a Fury web-mode environment (web/README.md).

First start: draw a machine for the OS and locale env.json names -- the
fingerprint seed the browser derives its canvas, audio, WebGL and client-rect
noise and its GPU from, a core count, a screen and a font set -- and keep it
in /config/fury/identity.json. Every start after that reuses it, so the
environment is the same device every time it opens. Only the timezone is
taken from env.json again, because the agent resolves it from the proxy at
every start.

The browser is restarted when it is closed, comes back with the tabs it had,
and opens the start pages only the first time (or when one is added), as the
Camoufox image's launcher does (web/camoufox/launch.py).
"""

import json
import os
import random
import shutil
import signal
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
FONT_DIR = STATE / 'fonts'
FONTS_CONF = STATE / 'fonts.conf'
LOG = STATE / 'launch.log'
OPENED = STATE / 'start-urls-opened.json'
COOKIE_IMPORT = STATE / 'import' / 'firefox-cookies.sqlite'
SESSION_IMPORT = STATE / 'import' / 'firefox-session.jsonlz4'
IMPORT_RESULT = STATE / 'cookie-import.json'
PROFILE = Path('/config/profile')
STAY_DOWN = Path('/tmp/fury-stay-down')
RELAY = ('127.0.0.1', 8080)
EXE = '/opt/chromium/chrome'
BUNDLE = Path('/opt/fury-fonts')

# Screens with a device pixel ratio of 1 (the desktop has no other), up to
# 1920x1200: every desktop pixel is memory and encoding work in the container.
SCREENS = {
    'windows': [((1920, 1080), 55), ((1366, 768), 10), ((1600, 900), 8), ((1440, 900), 6),
                ((1680, 1050), 6), ((1920, 1200), 6), ((1280, 1024), 4), ((1536, 864), 5)],
    'macos': [((1920, 1080), 45), ((1440, 900), 25), ((1680, 1050), 20), ((1920, 1200), 10)],
    'linux': [((1920, 1080), 60), ((1366, 768), 10), ((1600, 900), 10), ((1920, 1200), 10), ((1440, 900), 10)],
}
CORES = {
    'windows': [(4, 15), (6, 10), (8, 30), (12, 20), (16, 20), (20, 5)],
    'macos': [(8, 45), (10, 20), (12, 20), (14, 10), (16, 5)],
    'linux': [(4, 15), (8, 35), (12, 20), (16, 25), (32, 5)],
}
# The OS version the UA client hints report, by the font base drawn: one
# machine runs one OS version and has that version's fonts.
PLATFORM_VERSIONS = {
    'win11': '19.0.0',
    'sonoma': '14.7.6',
    'tahoe26': '26.6.2',
    'macos27': '27.0.0',
    'ubuntu2404': '6.8.0',
    'ubuntu2604': '7.0.0',
}
OS_KEYS = {'windows': 'win', 'macos': 'mac', 'linux': 'lin'}

# Chromium's preferences an environment keeps: its tabs at every start, and
# no question about restoring them after a stop that could not wait.
KEEP_PREFS = {
    ('session', 'restore_on_startup'): 1,
    ('profile', 'exit_type'): 'Normal',
    ('profile', 'exited_cleanly'): True,
    ('credentials_enable_service',): True,
    ('autofill', 'profile_enabled'): True,
    ('browser', 'check_default_browser'): False,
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


def weighted(rng: random.Random, items):
    return rng.choices([v for v, _ in items], weights=[w for _, w in items])[0]


def draw_fonts(os_name: str, seed: int, locale: str) -> tuple[list[str], str]:
    """One plausible machine's font families and its OS-version base, drawn
    the way Camoufox draws them for the same bundle."""
    from camoufox import fingerprints as fp

    families = fp._generate_random_font_subset(os_name, seed=seed, locale=locale)
    base_fonts = fp._pick_base(OS_KEYS[os_name], random.Random(seed))
    base = next(
        (b['id'] for b in fp._load_font_bases().get(OS_KEYS[os_name], []) if b['fonts'] == base_fonts),
        '',
    )
    return families, base


def draw(env: dict) -> dict:
    """A new machine for this environment, kept from now on."""
    os_name = env['os']
    seed = random.SystemRandom().randrange(1, 2**31 - 1)
    rng = random.Random(seed)
    width, height = weighted(rng, SCREENS[os_name])
    cores = weighted(rng, CORES[os_name])
    fonts, base = draw_fonts(os_name, seed, env['locale'])
    identity = {
        'version': 1,
        'engine': 'chromium',
        'drawn_at': datetime.now(timezone.utc).isoformat(timespec='seconds'),
        'os': os_name,
        'locale': env['locale'],
        'chromium': os.environ.get('FURY_CHROMIUM_VERSION', ''),
        'seed': seed,
        'platform_version': PLATFORM_VERSIONS.get(base, ''),
        'font_base': base,
        'cores': cores,
        'screen': [width, height],
        'fonts': fonts,
    }
    tmp = IDENTITY.with_suffix('.tmp')
    tmp.write_text(json.dumps(identity, indent=1, ensure_ascii=False))
    tmp.replace(IDENTITY)
    log(f'drew a {os_name} machine: seed {seed}, {cores} cores, {width}x{height}, {len(fonts)} font families ({base})')
    return identity


def load_identity(env: dict) -> dict:
    if IDENTITY.exists():
        identity = json.loads(IDENTITY.read_text())
        if identity['os'] != env['os']:
            raise SystemExit(f'identity.json is a {identity["os"]} machine and env.json asks for {env["os"]}')
        return identity
    return draw(env)


def variable_family(name: str, index: dict) -> str:
    """The family of a variable font whose named instances a list names on
    their own ("Segoe UI Variable Display" is an instance of "Segoe UI
    Variable", "Sitka Banner" of "Sitka"): the longest indexed family the
    name starts with."""
    words = name.split()
    for n in range(len(words) - 1, 0, -1):
        if ' '.join(words[:n]) in index:
            return ' '.join(words[:n])
    return ''


def link_fonts(identity: dict) -> None:
    """The identity's faces, linked into a directory of their own, and a
    fonts.conf that names only it: what the browser sees is exactly the drawn
    machine's fonts, whatever else the bundle or the image has. Rebuilt at
    every start, so an image with a moved bundle still links the same faces."""
    index = json.loads((BUNDLE / 'index.json').read_text())
    conf = (BUNDLE / 'fontconfig' / identity['os'] / 'fonts.conf').read_text()
    want, missing = set(), []
    for fam in identity['fonts']:
        files = index.get(fam) or index.get(variable_family(fam, index), [])
        want.update(files)
        # Names fonts.conf rewrites to another family have no file of their own.
        if not files and f'<string>{fam}</string>' not in conf:
            missing.append(fam)
    if missing:
        log(f'{len(missing)} drawn font families are not in this image\'s bundle: {", ".join(missing[:8])}')
    tmp = FONT_DIR.with_name('fonts.tmp')
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir(parents=True)
    for rel in sorted(want):
        (tmp / rel.replace('/', '__')).symlink_to(BUNDLE / 'fonts' / rel)
    shutil.rmtree(FONT_DIR, ignore_errors=True)
    tmp.rename(FONT_DIR)
    marker = '<dir prefix="cwd">fonts</dir>'
    if marker not in conf:
        raise SystemExit('the bundle\'s fonts.conf has no font directory to replace')
    conf = conf.replace(marker, f'<dir>{FONT_DIR}</dir>\n\t<cachedir>{STATE / "fontcache"}</cachedir>')
    FONTS_CONF.write_text(conf)


def set_display(width: int, height: int) -> None:
    """Size the desktop to the drawn screen; viewers scale it (Dockerfile)."""
    mode = f'{width}x{height}'
    if subprocess.run(['xrandr', '-s', mode], capture_output=True).returncode == 0:
        return
    out = subprocess.run(['xrandr'], capture_output=True, text=True).stdout
    output = next((line.split()[0] for line in out.splitlines() if ' connected' in line), 'VNC-0')
    w, h = str(width), str(height)
    subprocess.run(['xrandr', '--newmode', mode, '60', w, w, w, w, h, h, h, h], capture_output=True)
    subprocess.run(['xrandr', '--addmode', output, mode], capture_output=True)
    r = subprocess.run(['xrandr', '--output', output, '--mode', mode], capture_output=True, text=True)
    if r.returncode != 0:
        log(f'could not size the desktop to {mode}: {r.stderr.strip()}')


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


def accept_languages(locale: str) -> str:
    lang = locale.split('-')[0]
    out = [locale, lang]
    if lang != 'en':
        out += ['en-US', 'en']
    return ','.join(dict.fromkeys(out))


def browser_args(env: dict, identity: dict) -> list[str]:
    """The flags the identity and this start's exit give the browser."""
    width, height = identity['screen']
    args = [
        f'--fingerprint={identity["seed"]}',
        f'--fingerprint-platform={identity["os"]}',
        '--fingerprint-brand=Chrome',
        f'--fingerprint-hardware-concurrency={identity["cores"]}',
        # The fonts are the drawn machine's own set (link_fonts); hiding some
        # of them again would make it a set no real machine has.
        '--disable-spoofing=font',
        f'--lang={identity["locale"]}',
        f'--accept-lang={accept_languages(identity["locale"])}',
        f'--timezone={env["timezone"]}',
        # Everything goes to the relay, localhost included (which the relay
        # refuses), and nothing resolves here. The namespace's firewall
        # refuses the browser anything else anyway.
        f'--proxy-server=http://{RELAY[0]}:{RELAY[1]}',
        '--proxy-bypass-list=<-loopback>',
        f'--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE {RELAY[0]}',
        '--force-webrtc-ip-handling-policy=disable_non_proxied_udp',
        '--webrtc-ip-handling-policy=disable_non_proxied_udp',
        '--no-first-run',
        '--no-default-browser-check',
        '--password-store=basic',
        '--disable-background-networking',
        # WebGL is drawn in software here; without this Chromium turns it off.
        '--enable-unsafe-swiftshader',
        f'--window-size={width},{height}',
        '--window-position=0,0',
        '--start-maximized',
        # Several environments share one Docker allowance.
        '--renderer-process-limit=4',
        # Unloads background tabs when the machine runs short of memory
        # (web/chromium/guard): Chrome on Linux does not, and the kernel
        # kills page processes instead ("Aw, Snap!", error code 9).
        '--load-extension=/opt/fury/guard',
    ]
    if identity.get('platform_version'):
        args.append(f'--fingerprint-platform-version={identity["platform_version"]}')
    args += extra_args()
    return args


def extra_args() -> list[str]:
    """Docker's default seccomp profile refuses the user namespaces Chromium's
    sandbox is built on; without it Chromium refuses to start at all. The
    container is the boundary instead (no network but the relay, no new
    privileges)."""
    return ['--no-sandbox', '--test-type']


def set_prefs() -> None:
    prefs_path = PROFILE / 'Default' / 'Preferences'
    try:
        prefs = json.loads(prefs_path.read_text())
    except (OSError, ValueError):
        prefs = {}
    for path, value in KEEP_PREFS.items():
        node = prefs
        for k in path[:-1]:
            node = node.setdefault(k, {})
        node[path[-1]] = value
    prefs_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = prefs_path.with_name('Preferences.fury-tmp')
    tmp.write_text(json.dumps(prefs))
    tmp.replace(prefs_path)


def prepare() -> tuple[dict, dict, dict]:
    """env.json, the kept identity, and the child environment the browser
    starts with."""
    env = json.loads(ENV_FILE.read_text())
    STATE.mkdir(parents=True, exist_ok=True)
    PROFILE.mkdir(parents=True, exist_ok=True)
    identity = load_identity(env)
    have = os.environ.get('FURY_CHROMIUM_VERSION', '')
    if identity.get('chromium') and have and identity['chromium'] != have:
        # A newer Chrome on the same machine is what an update looks like.
        log(f'the browser is now {have}; this environment was drawn on {identity["chromium"]}')
    child_env = dict(os.environ)
    child_env['FONTCONFIG_FILE'] = str(FONTS_CONF)
    child_env.setdefault('LP_NUM_THREADS', '2')
    return env, identity, child_env


def start_pages(env: dict) -> list[str]:
    want = [u for u in env.get('start_urls') or [] if u.startswith(('http://', 'https://'))]
    try:
        done = list(json.loads(OPENED.read_text()))
    except (OSError, ValueError):
        ran = (PROFILE / 'Default' / 'Sessions').exists()
        done = list(want) if ran else []
    new = [u for u in want if u not in done]
    tmp = OPENED.with_suffix('.tmp')
    tmp.write_text(json.dumps(done + new, ensure_ascii=False))
    tmp.replace(OPENED)
    return new


def drop_stale_locks() -> None:
    """A profile names the host that holds it; every container is a new host,
    so the lock of one that was removed would make Chromium refuse the
    profile as in use elsewhere. Only called when no browser runs here."""
    for n in ('SingletonLock', 'SingletonCookie', 'SingletonSocket'):
        p = PROFILE / n
        if p.is_symlink() or p.exists():
            p.unlink()


def mozlz4(path: Path) -> bytes:
    """A Firefox .jsonlz4 file: a magic, the size, then one LZ4 block. The
    image has no lz4 module, and a block is a few lines to undo."""
    b = path.read_bytes()
    if b[:8] != b'mozLz40\0':
        raise ValueError(f'{path.name} is not a mozLz4 file')
    src, i, n, dst = b[12:], 0, len(b) - 12, bytearray()
    while i < n:
        token = src[i]
        i += 1
        lit = token >> 4
        if lit == 15:
            while True:
                x = src[i]
                i += 1
                lit += x
                if x != 255:
                    break
        dst += src[i : i + lit]
        i += lit
        if i >= n:
            break
        off = src[i] | (src[i + 1] << 8)
        i += 2
        m = token & 15
        if m == 15:
            while True:
                x = src[i]
                i += 1
                m += x
                if x != 255:
                    break
        m += 4
        s = len(dst) - off
        if off >= m:
            dst += dst[s : s + m]
        else:
            for k in range(m):
                dst.append(dst[s + k])
    return bytes(dst)


def devtools_cookie(name, value, host, path, secure, http_only, same_site, expires=None) -> dict:
    c = {'name': name, 'value': value, 'path': path or '/', 'secure': bool(secure), 'httpOnly': bool(http_only)}
    if expires is not None:
        c['expires'] = expires
    if host.startswith('.'):
        c['domain'] = host
    else:
        # A url and no domain is how DevTools makes a host-only cookie.
        c['url'] = f'{"https" if secure else "http"}://{host}{c["path"]}'
    # 0 none, 1 lax, 2 strict; 256 is "not set", which Chrome reads as lax
    # by itself. Chrome refuses SameSite=None without Secure.
    if same_site == 1:
        c['sameSite'] = 'Lax'
    elif same_site == 2:
        c['sameSite'] = 'Strict'
    elif same_site == 0 and secure:
        c['sameSite'] = 'None'
    return c


def firefox_cookies(db: Path, session: Path) -> tuple[list[dict], int]:
    """Firefox's cookies as DevTools' Network.setCookies takes them, and how
    many were left out: expired ones, and those Firefox keeps apart by
    container or partition, which a plain Chrome profile has no place for.
    Lasting cookies are in cookies.sqlite; session cookies only in the
    session file, which Firefox restores them from."""
    import sqlite3

    out, skipped, seen = [], 0, set()
    if db.exists():
        con = sqlite3.connect(str(db))
        try:
            rows = con.execute(
                'SELECT name, value, host, path, expiry, isSecure, isHttpOnly, sameSite, originAttributes FROM moz_cookies'
            ).fetchall()
        finally:
            con.close()
        now = time.time()
        for name, value, host, path, expiry, secure, http_only, same_site, origin in rows:
            # Older Firefox kept seconds; newer ones keep milliseconds.
            expires = expiry / 1000 if expiry > 10**11 else expiry
            if origin or not host or expires <= now:
                skipped += 1
                continue
            seen.add((host, name, path))
            out.append(devtools_cookie(name, value, host, path, secure, http_only, same_site, expires))
    if session.exists():
        for c in json.loads(mozlz4(session)).get('cookies') or []:
            o = c.get('originAttributes') or {}
            apart = o.get('userContextId') or o.get('privateBrowsingId') or o.get('partitionKey') or o.get('firstPartyDomain')
            key = (c.get('host') or '', c.get('name') or '', c.get('path') or '/')
            if apart or not key[0] or key in seen:
                skipped += 1
                continue
            seen.add(key)
            out.append(devtools_cookie(key[1], c.get('value') or '', key[0], key[2], c.get('secure'), c.get('httponly'), c.get('sameSite', 256)))
    return out, skipped

def import_cookies(child_env: dict) -> None:
    """Firefox's cookies, left here by a switch from the Firefox engine
    (agent/src/web.rs, switch_engine), written into this profile by the
    browser itself through DevTools, so the database has Chrome's own schema
    and encryption. Runs once, before the profile's first real start."""
    if not COOKIE_IMPORT.parent.exists():
        return
    from playwright.sync_api import sync_playwright

    result = {'at': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())}
    try:
        cookies, skipped = firefox_cookies(COOKIE_IMPORT, SESSION_IMPORT)
        failed = 0
        with sync_playwright() as p:
            ctx = p.chromium.launch_persistent_context(
                str(PROFILE),
                executable_path=EXE,
                headless=True,
                env=child_env,
                args=[
                    # No network is needed, and none is to be had.
                    f'--proxy-server=http://{RELAY[0]}:{RELAY[1]}',
                    '--host-resolver-rules=MAP * ~NOTFOUND',
                    '--password-store=basic',
                    '--no-first-run',
                    *extra_args(),
                ],
                ignore_default_args=['--enable-automation'],
            )
            try:
                page = ctx.pages[0] if ctx.pages else ctx.new_page()
                cdp = ctx.new_cdp_session(page)
                for i in range(0, len(cookies), 200):
                    batch = cookies[i : i + 200]
                    try:
                        cdp.send('Network.setCookies', {'cookies': batch})
                    except Exception:
                        # One cookie Chrome refuses fails the batch: one by one.
                        for c in batch:
                            try:
                                cdp.send('Network.setCookies', {'cookies': [c]})
                            except Exception:
                                failed += 1
                stored = len(cdp.send('Network.getAllCookies')['cookies'])
            finally:
                ctx.close()
        result.update(imported=len(cookies) - failed, skipped=skipped, failed=failed, stored=stored)
        log(f'imported {result["imported"]} cookies from Firefox ({skipped} expired or partitioned, {failed} refused by Chrome)')
    except Exception as e:  # noqa: BLE001 -- the browser starts either way
        result['error'] = f'{type(e).__name__}: {e}'
        log(f'could not import the cookies from Firefox: {result["error"]}')
    shutil.rmtree(COOKIE_IMPORT.parent, ignore_errors=True)
    # The headless run's session is not one to restore, and its presence
    # would read as "started before" (start_pages).
    shutil.rmtree(PROFILE / 'Default' / 'Sessions', ignore_errors=True)
    IMPORT_RESULT.write_text(json.dumps(result))


def launch() -> None:
    env, identity, child_env = prepare()
    link_fonts(identity)
    set_display(*identity['screen'])
    if browser_pid() is None:
        drop_stale_locks()
        import_cookies(child_env)
    set_prefs()
    wait_for_relay()
    pages = start_pages(env)
    log(f'starting: exit {env.get("exit_ip")} {env.get("country")} {env["timezone"]}, {len(pages)} new start page(s)')
    cmd = [EXE, f'--user-data-dir={PROFILE}', *browser_args(env, identity), *pages]
    sys.stdout.flush()
    os.execve(cmd[0], cmd, child_env)


NOT_STARTED = 78


def run_loop() -> int:
    while True:
        if STAY_DOWN.exists():
            time.sleep(1)
            continue
        code = subprocess.run([sys.executable, __file__, '--run']).returncode
        if code == NOT_STARTED:
            time.sleep(15)
        elif STAY_DOWN.exists():
            log(f'browser quit ({code}); the environment is stopping')
        else:
            log(f'browser exited ({code}); starting it again')
            time.sleep(2)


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
    """A second, headless copy of this environment's browser on a throwaway
    profile opens `url` through the relay and prints what the page sees."""
    from playwright.sync_api import sync_playwright

    env, identity, child_env = prepare()
    link_fonts(identity)
    wait_for_relay()
    args = [a for a in browser_args(env, identity) if not a.startswith(('--start-maximized', '--window-'))]
    with sync_playwright() as p:
        browser = p.chromium.launch(
            executable_path=EXE,
            args=args,
            env=child_env,
            headless=True,
            ignore_default_args=['--enable-automation'],
        )
        try:
            page = browser.new_page()
            page.goto(url, wait_until='domcontentloaded', timeout=45_000)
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


def browser_pid() -> int | None:
    """The running browser's main process for this profile, if there is one."""
    profile_arg = f'--user-data-dir={PROFILE}'.encode()
    for d in Path('/proc').iterdir():
        if not d.name.isdigit():
            continue
        try:
            args = (d / 'cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        if args[0] == EXE.encode() and profile_arg in args and not any(a.startswith(b'--type=') for a in args):
            return int(d.name)
    return None


def running_browser() -> int:
    if not IDENTITY.exists():
        raise SystemExit('this environment has not started its browser yet')
    pid = browser_pid()
    if pid is None:
        raise SystemExit('the browser is not running; it comes back on its own a few seconds after it is closed')
    return pid


def open_pages(urls: list[str]) -> int:
    """New tabs in the running browser: a second process on the same profile
    hands them to it over the profile's singleton socket and exits."""
    running_browser()
    _, _, child_env = prepare()
    for u in urls:
        if not u.startswith(('http://', 'https://')):
            raise SystemExit(f'{u}: only http and https pages')
        r = subprocess.run(
            [EXE, f'--user-data-dir={PROFILE}', *extra_args(), u],
            env=child_env,
            capture_output=True,
            text=True,
            timeout=30,
        )
        if r.returncode != 0:
            raise SystemExit(f'the browser did not take {u}: {r.stderr.strip()[-300:]}')
    log(f'opened {len(urls)} page(s) on request')
    print(json.dumps({'opened': len(urls)}))
    return 0


def alive(pid: int) -> bool:
    try:
        return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0] != 'Z'
    except (OSError, IndexError):
        return False


def gone(pid: int, seconds: float) -> bool:
    deadline = time.monotonic() + seconds
    while alive(pid):
        if time.monotonic() > deadline:
            return False
        time.sleep(0.2)
    return True


def press(pid: int, keys: str) -> None:
    """Keys to the browser's window, the one in front if it has several."""

    def xdotool(*args: str) -> str:
        return subprocess.run(['xdotool', *args], capture_output=True, text=True, timeout=10).stdout

    windows = xdotool('search', '--onlyvisible', '--pid', str(pid)).split()
    if not windows:
        raise SystemExit('the browser has no window open')
    active = xdotool('getactivewindow').strip()
    window = active if active in windows else windows[-1]
    r = subprocess.run(
        ['xdotool', 'windowactivate', '--sync', window, 'key', '--clearmodifiers', keys],
        capture_output=True,
        text=True,
        timeout=10,
    )
    if r.returncode != 0:
        raise SystemExit(f'the browser window did not take the keys: {r.stderr.strip()[-300:]}')


def reload_page() -> int:
    press(running_browser(), 'F5')
    print(json.dumps({'reloaded': True}))
    return 0


def quit_browser(stay_down: bool) -> int:
    """Chromium closes the way it does when a person quits on SIGTERM: it
    writes its session, cookies and saved forms out first. One that does not
    go is killed."""
    if stay_down:
        STAY_DOWN.touch()
    try:
        pid = running_browser()
    except SystemExit:
        print(json.dumps({'quit': 'not running'}))
        return 0
    how = 'quit'
    os.kill(pid, signal.SIGTERM)
    if not gone(pid, 25):
        how = 'killed'
        os.kill(pid, signal.SIGKILL)
        gone(pid, 5)
    log(f'browser {how} on request')
    print(json.dumps({'quit': how}))
    return 0


def main() -> int:
    if '--open' in sys.argv:
        i = sys.argv.index('--open')
        return open_pages(sys.argv[i + 1 :])
    if '--check' in sys.argv:
        i = sys.argv.index('--check')
        url = sys.argv[i + 1] if i + 1 < len(sys.argv) else 'https://example.com/'
        return check(url)
    if '--reload' in sys.argv:
        return reload_page()
    if '--quit' in sys.argv:
        return quit_browser(stay_down='--stay-down' in sys.argv)
    if '--loop' in sys.argv:
        return run_loop()
    if '--run' in sys.argv:
        try:
            launch()
        except SystemExit as e:
            log(f'not starting: {e}')
        except Exception as e:  # noqa: BLE001 -- the loop must survive to report
            log(f'not starting: {type(e).__name__}: {e}')
        return NOT_STARTED
    launch()
    return 0


if __name__ == '__main__':
    sys.exit(main())
