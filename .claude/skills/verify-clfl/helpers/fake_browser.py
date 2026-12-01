#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""Stands in for the user's browser during verification. clfl gets it as $BROWSER.
  fake_browser.py <authorize-url>           click "approve", then follow the redirect to clfl's loopback listener
  fake_browser.py print <authorize-url>     click "approve", print the redirect URL (headless: the user copies it)
  fake_browser.py deny <authorize-url>      click "deny" and follow the redirect
Refuses any host that is not 127.0.0.1, so it can never act on a real consent page.
Every visit is appended to $CLFL_VERIFY_DIR/browser.log."""
import os, sys, time, urllib.error, urllib.parse, urllib.request

args = sys.argv[1:]
mode = args.pop(0) if args and args[0] in ("print", "deny") else "follow"
url = args[0]
if urllib.parse.urlparse(url).hostname != "127.0.0.1":
    sys.exit(f"fake_browser: refusing non-loopback URL host {urllib.parse.urlparse(url).hostname!r}")
if mode == "deny": url += "&deny=1"
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a): return None
op = urllib.request.build_opener(NoRedirect)
try: r = op.open(url); loc = None
except urllib.error.HTTPError as e: loc = e.headers.get("Location"); r = e
log = os.path.join(os.environ.get("CLFL_VERIFY_DIR", "/tmp"), "browser.log")
with open(log, "a") as f: f.write(f"{time.time():.3f} {mode} status={r.status if hasattr(r, 'status') else r.code} redirect_host={urllib.parse.urlparse(loc or '').netloc}\n")
if not loc: sys.exit("fake_browser: authorize did not redirect")
if mode == "print": print(loc); sys.exit(0)
if urllib.parse.urlparse(loc).hostname != "127.0.0.1": sys.exit("fake_browser: redirect is not loopback")
print(urllib.request.urlopen(loc, timeout=10).read().decode()[:200])
