"""Use Portal Libraries directly from create-assets. Python 3.11+, no Desktop runtime.

  portal.py install --source PATH_TO_PORTAL_REPO
  portal.py install --github OWNER/REPO
  portal.py profiles
  portal.py --account UUID --profile UUID catalog
  portal.py --account UUID --profile UUID match keyboard "multiple selection"
  portal.py --account UUID --profile UUID serve
  portal.py --account UUID --profile UUID freshness --library UUID keyboard
"""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit
import uuid

REVISION = "030ced6d05d2e4fb4e345c02e00c355deb1f51df"
FILES = {
    "libraries.py": "0e8df046ab33644821bcf5fc4fa733065090fc6253f5a081ea2207f71a16bc39",
    "library_freshness.py": "1bde0fec452442cbaa1796aeba0a10f38ca79847f23ab3edf10019bc22883657",
    "library_match.py": "d5bf5bc6d527dad8d4a623578b0568d3641285cd70bc448bf852b70c5e9c88ef",
    "library_schema.py": "34fc37f34653cab3102c12252d96cd897e0f4eb501335cd0db0a3bd2a767bc5c",
}


def cache():
    directory = os.getenv("PORTAL_LIBRARY_CLIENT_HOME")
    return (Path(directory) if directory else Path.home()/".cache"/"handshake-libraries") / REVISION


class ClientIntegrityError(ValueError):
    pass


def checked(name, data):
    if hashlib.sha256(data).hexdigest() != FILES[name]:
        raise ClientIntegrityError("Client verification failed for " + name)
    return data


def install(args):
    parser = argparse.ArgumentParser()
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--source", type=Path)
    source.add_argument("--github")
    options = parser.parse_args(args)
    if options.github and not re.fullmatch(r"[a-zA-Z0-9_-]+/[a-zA-Z0-9_.-]+", options.github):
        parser.error("Use OWNER/REPO")
    env = {k:v for k,v in os.environ.items() if not k.startswith("PORTAL_LIBRARY_")}
    env.update(GIT_TERMINAL_PROMPT="0", GH_PROMPT_DISABLED="1")
    payload = {}
    for name in FILES:
        path = "product/connectors/" + name
        command = (["git", "-C", str(options.source), "show", REVISION + ":" + path] if options.source else
                   ["gh", "api", "--hostname", "github.com", "-H", "Accept: application/vnd.github.raw+json",
                    "repos/" + options.github + "/contents/" + path + "?ref=" + REVISION])
        result = subprocess.run(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60, check=True)
        payload[name] = checked(name, result.stdout)
    target = cache()
    target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    if not target.exists():
        with tempfile.TemporaryDirectory(dir=target.parent) as temp:
            for name, data in payload.items():
                (Path(temp)/name).write_bytes(data)
            Path(temp).rename(target)
    for name in FILES:
        checked(name, (target/name).read_bytes())
    print(json.dumps(dict(revision=REVISION, verified=len(FILES))))


def main(argv):
    if argv[:1] == ["install"]:
        return install(argv[1:])
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter,
                                     allow_abbrev=False)
    parser.add_argument("--account", type=uuid.UUID)
    parser.add_argument("--profile", type=uuid.UUID)
    parser.add_argument("--allow-write", action="store_true")
    parser.add_argument("command")
    parser.add_argument("args", nargs=argparse.REMAINDER)
    options = parser.parse_args(argv)
    keys = [arg.split("=", 1)[0] for arg in argv]
    if any(keys.count(key) > 1 for key in ("--account", "--profile", "--allow-write")):
        parser.error("Supply scope and permissions once")
    if options.command == "profiles":
        if options.account or options.profile or options.allow_write or options.args:
            parser.error("Use profiles alone to discover your account and profiles")
    elif not options.account or not options.profile:
        parser.error("Choose --account and --profile UUIDs from profiles")
    if options.command.startswith("-") or any(
            arg.startswith("--") and any(key.startswith(arg.split("=")[0])
            for key in ("--allow-write", "--account", "--profile")) for arg in options.args):
        parser.error("Supply scope and permissions once, before the operation")
    origin = os.environ.setdefault("PORTAL_LIBRARY_ORIGIN", "https://handshake-portal.com")
    parsed = urlsplit(origin)
    if origin != "https://handshake-portal.com" and not (
            parsed.scheme == "http" and parsed.hostname in ("127.0.0.1", "::1")):
        parser.error("Only the hosted Portal and numeric loopback fixtures are supported")
    with tempfile.TemporaryDirectory() as folder:
        for name in FILES:
            (Path(folder)/name).write_bytes(checked(name, (cache()/name).read_bytes()))
        # Import only the verified bytes, never adjacent modules or bytecode from the cache.
        sys.path.insert(0, folder)
        sys.dont_write_bytecode = True
        import libraries
        profile = str(options.profile)
        if options.args in (["--help"], ["-h"]) and options.command in {*libraries.TOOLS, "serve", "compare"}:
            sys.argv = ["libraries.py", options.command, "--help"]
            return libraries.main()
        if options.command == "profiles":
            user = libraries.Portal("private", False)._send("/api/auth/me")
            print(json.dumps(dict(account_id=user["account_id"], profiles=[
                dict(id=p["profile_id"], name=p["name"]) for p in user["profiles"]])))
            return
        if options.command == "freshness":
            import library_freshness
            sys.argv = ["library_freshness.py", "--account", str(options.account), "--profile", profile, *options.args]
            return library_freshness.main()
        client = libraries.Portal(profile, options.allow_write)
        if client.call("profiles", {})["account_id"] != str(options.account):
            raise ValueError("Unexpected account")
        if options.command == "serve":
            if options.args:
                parser.error("serve takes no additional arguments")
            return libraries.serve(client)
        sys.argv = ["libraries.py", "--profile", profile]
        if options.allow_write:
            sys.argv.append("--allow-write")
        sys.argv.extend([options.command, *options.args])
        return libraries.main()


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError, KeyError, TypeError, RecursionError, subprocess.SubprocessError, http.client.HTTPException) as err:
        recovery = "Verify client installation, account, profile and session."
        if isinstance(err, FileNotFoundError):
            recovery = "Check Git or GitHub CLI and install the pinned client from a trusted source."
        elif isinstance(err, ClientIntegrityError):
            recovery = "Client integrity check failed. Install into a clean private client directory."
        elif "libraries" in sys.modules and isinstance(err, sys.modules["libraries"].PortalError):
            recovery = str(err)
        print(json.dumps({"status": "unavailable", "reason": type(err).__name__,
                          "recovery": recovery}), file=sys.stderr)
        sys.exit(2)
