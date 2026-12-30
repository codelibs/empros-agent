#!/usr/bin/env python3
# Copyright 2026 the CodeLibs Project and the Others.
# SPDX-License-Identifier: Apache-2.0
"""Checks empros-agent against a real Fess.

Downloads the Fess zip, sets up OpenSearch and the CSV list data store with
fess-setup, and starts both. Then, for each way of writing the URLs:

1. indexes a tree with the Fess file crawler,
2. changes the tree while empros-agent watches it,
3. loads the list files of the agent with the CSV list data store,
4. indexes the changed tree again from nothing, and compares the two indexes.

Needs Java 21 and the free ports 8080 and 9200; it stops if anything already answers
there, because it empties the search index. On Windows it also needs an
administrator: it creates a share and a local account, and removes them at the end.

    cargo build --release
    python tests/fess/verify.py
"""

import argparse
import collections
import json
import os
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WINDOWS = os.name == "nt"
ENGINE = "http://localhost:9200"
FESS = "http://localhost:8080"
SHARE = "emprosfess"
ACCOUNT = "emprosfess"
FLUSH_SECONDS = 5

# Names with characters that a URL or a CSV file treats specially.
NAMES = [
    "plain.txt",
    "a space.txt",
    "日本語ファイル.txt",
    "hash#1.txt",
    "per%cent.txt",
    "lit%20name.txt",
    "plus+one.txt",
    "R&D.txt",
    "Bob's.txt",
    "copy (1).txt",
    "a,b.txt",
    "br[1].txt",
    "semi;eq=@$!~.txt",
    "cur{}^`.txt",
    "emoji\U0001f600.txt",
    "wide\u3000space.txt",
]
if not WINDOWS:
    NAMES += ['q?.txt', 'dq"x.txt', "lt<gt>|.txt", "back\\slash.txt", "col:on.txt"]
SUB = "sub dir #"

token = None


def request(method, url, body=None, timeout=60):
    headers = {"Content-Type": "application/json"}
    if token and url.startswith(FESS):
        headers["Authorization"] = "Bearer " + token
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    with urllib.request.urlopen(req, timeout=timeout) as response:
        return json.loads(response.read() or "{}")


def admin(method, path, body=None):
    try:
        response = request(method, f"{FESS}/api/admin/{path}", body)["response"]
    except urllib.error.HTTPError as e:
        raise RuntimeError(f"{method} {path}: {e.code} {e.read().decode(errors='replace')}")
    if response["status"] != 0:
        raise RuntimeError(f"{method} {path}: {response}")
    return response


def wait_for(url, process, seconds):
    end = time.time() + seconds
    while time.time() < end:
        if process.poll() is not None:
            raise RuntimeError(f"the server for {url} exited with {process.returncode}")
        try:
            return request("GET", url, timeout=10)
        except (OSError, ValueError):
            time.sleep(2)
    raise RuntimeError(f"{url} did not answer in {seconds} seconds")


def start(command, log, env=None):
    group = (
        {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP}
        if WINDOWS
        else {"start_new_session": True}
    )
    with open(log, "wb") as out:
        return subprocess.Popen(
            command, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT, env=env, **group
        )


def stop(process):
    """Stops a process that start() returned, with its children."""
    if process.poll() is not None:
        return
    if WINDOWS:
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(process.pid)], capture_output=True)
    else:
        os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(60)
    except subprocess.TimeoutExpired:
        if not WINDOWS:
            os.killpg(process.pid, signal.SIGKILL)
        process.wait(30)


def check_free(*ports):
    """The run empties the search index, so it must never reach a server it did not start."""
    for port in ports:
        try:
            socket.create_connection(("localhost", port), timeout=5).close()
        except OSError:
            continue
        raise RuntimeError(f"port {port} is in use; stop the server there first")


def fess_script(home, name, *args):
    if WINDOWS:
        return ["cmd", "/c", str(home / "bin" / f"{name}.bat"), *args]
    return ["sh", str(home / "bin" / name), *args]


def setup(version, work):
    """Unpacks Fess and lets fess-setup add OpenSearch and the data store plugin."""
    home = work / f"fess-{version}"
    if not home.exists():
        archive = work / f"fess-{version}.zip"
        urllib.request.urlretrieve(
            f"https://github.com/codelibs/fess/releases/download/fess-{version}/fess-{version}.zip",
            archive,
        )
        with zipfile.ZipFile(archive) as z:
            z.extractall(work)
        subprocess.run(fess_script(home, "fess-setup", "install", "opensearch"), check=True)
        subprocess.run(
            fess_script(home, "fess-setup", "install", "plugin", "fess-ds-csv"), check=True
        )
    engine = next(p for p in (home / "opensearch").iterdir() if p.is_dir())
    config = engine / "config" / "opensearch.yml"
    if not re.search(r"(?m)^discovery\.type:", config.read_text(encoding="utf-8")):
        with config.open("a", encoding="utf-8") as f:
            f.write("\ndiscovery.type: single-node\n")
    return home, engine


def create_token():
    """An access token for the admin API, written straight into the index of Fess."""
    value = "empros" + secrets.token_hex(24)
    now = int(time.time() * 1000)
    request(
        "POST",
        f"{ENGINE}/fess_config.access_token/_doc?refresh=true",
        {
            "name": "empros-verify",
            "token": value,
            "permissions": ["Radmin-api"],
            "createdBy": "admin",
            "createdTime": now,
            "updatedBy": "admin",
            "updatedTime": now,
        },
    )
    return value


def documents():
    """(url, content) of every document in the search index."""
    request("POST", f"{ENGINE}/fess.search/_refresh")
    hits = request(
        "POST", f"{ENGINE}/fess.search/_search", {"size": 10000, "_source": ["url", "content"]}
    )["hits"]["hits"]
    return [(h["_source"]["url"], h["_source"].get("content", "")) for h in hits]


def clear_index():
    request(
        "POST",
        f"{ENGINE}/fess.search/_delete_by_query?refresh=true&conflicts=proceed",
        {"query": {"match_all": {}}},
    )


def create_job(name, file_config=None, data_config=None):
    ids = lambda i: f'"{i}"' if i else ""
    script = (
        'return container.getComponent("crawlJob").logLevel("info").webConfigIds([])'
        f".fileConfigIds([{ids(file_config)}]).dataConfigIds([{ids(data_config)}])"
        ".jobExecutor(executor).execute();"
    )
    setting = {
        "name": name,
        "target": "all",
        "script_type": "javascript",
        "script_data": script,
        "cron_expression": "",
        "job_logging": "on",
        "crawler": "on",
        "available": "on",
        "sort_order": 10,
    }
    return name, admin("POST", "scheduler/setting", setting)["id"]


def job_logs(name):
    request("POST", f"{ENGINE}/fess_config.job_log/_refresh")
    hits = request("POST", f"{ENGINE}/fess_config.job_log/_search", {"size": 1000})["hits"]["hits"]
    return {h["_id"]: h["_source"] for h in hits if h["_source"].get("jobName") == name}


def run_job(job, timeout=900):
    name, job_id = job
    before = set(job_logs(name))
    end = time.time() + timeout
    # Right after Fess has booted its scheduler may refuse to start a job.
    refused_until = time.time() + 180
    while True:
        try:
            admin("PUT", f"scheduler/{job_id}/start")
            break
        except RuntimeError:
            if time.time() > refused_until:
                raise
            time.sleep(5)
    while time.time() < end:
        time.sleep(3)
        new = [log for key, log in job_logs(name).items() if key not in before]
        if new and new[0].get("jobStatus") in ("ok", "fail") and new[0].get("endTime"):
            if new[0]["jobStatus"] != "ok":
                raise RuntimeError(f"job {name} failed: {new[0].get('scriptResult')}")
            return
    raise RuntimeError(f"job {name} did not finish in {timeout} seconds")


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def empty(directory):
    """Removes the content but keeps the directory, which may be shared."""
    directory.mkdir(parents=True, exist_ok=True)
    for child in directory.iterdir():
        shutil.rmtree(child) if child.is_dir() else child.unlink()


def files_in(directory):
    return sum(1 for p in directory.rglob("*") if p.is_file())


def build(share, outside):
    folders = ["mod", "del", "ren", "keep", "日本語 del", "日本語 ren", "日本語 out"]
    folders += [f"日本語 del/{SUB}", f"日本語 ren/{SUB}"]
    for folder in folders:
        for name in NAMES:
            write(share / folder / name, f"original content of {name} in {folder}\n")
    for folder in ["日本語 in", f"日本語 in/{SUB}"]:
        for name in NAMES:
            write(outside / folder / name, f"moved in content of {name} in {folder}\n")


def change(share, outside):
    for name in NAMES:
        write(share / "new" / name, f"new content of {name}\n")
        write(share / "mod" / name, f"MODIFIED content of {name}\n")
        (share / "del" / name).unlink()
        (share / "ren" / name).rename(share / "ren" / f"renamed {name}")
    write(share / "new" / "nested" / "deeper" / "文書.txt", "new content in a nested folder\n")
    write(share / "new" / "short-lived.txt", "removed before it is listed\n")
    (share / "new" / "short-lived.txt").unlink()
    # How editors save: a temporary file, which the sample configuration excludes.
    write(share / "keep" / "saved.tmp", "saved through a temporary file\n")
    os.replace(share / "keep" / "saved.tmp", share / "keep" / NAMES[0])
    shutil.rmtree(share / "日本語 del")
    (share / "日本語 ren").rename(share / "日本語 renamed")
    (outside / "日本語 in").rename(share / "日本語 in")
    (share / "日本語 out").rename(outside / "日本語 out")


def agent_config(data, url):
    """The sample configuration for Fess with the paths and the URL of this run."""
    text = (ROOT / "dist" / "agent-fess.toml").read_text(encoding="utf-8")
    for old, new in [
        (
            'output_dir = "output"',
            f"output_dir = '{data / 'output'}'\nflush_interval_seconds = {FLUSH_SECONDS}",
        ),
        (r"path = 'D:\share'", f"path = '{data / 'share'}'"),
        ("url = 'smb://fileserver/share/'", f"url = '{url}'"),
    ]:
        if old not in text:
            raise RuntimeError(f"dist/agent-fess.toml has no line: {old}")
        text = text.replace(old, new)
    config = data / "agent.toml"
    config.write_text(text, encoding="utf-8")
    return config


def wait_for_list_files(output, timeout=120):
    """Waits until the agent has written nothing new for more than one interval."""
    end = time.time() + timeout
    last, since = None, time.time()
    while time.time() < end:
        names = sorted(p.name for p in output.iterdir()) if output.exists() else []
        if names != last:
            last, since = names, time.time()
        elif (
            names
            and not any(n.endswith(".tmp") for n in names)
            and time.time() - since > 2 * FLUSH_SECONDS
        ):
            return names
        time.sleep(1)
    raise RuntimeError(f"no complete list files in {output}: {last}")


def compare(actual, expected):
    problems = []
    for url, count in collections.Counter(url for url, _ in actual).items():
        if count > 1:
            problems.append(f"{count} documents: {url}")
    found, wanted = dict(actual), dict(expected)
    problems += [f"missing from the index: {u}" for u in sorted(wanted.keys() - found.keys())]
    problems += [f"left in the index: {u}" for u in sorted(found.keys() - wanted.keys())]
    problems += [
        f"old content: {u}" for u in sorted(found.keys() & wanted.keys()) if found[u] != wanted[u]
    ]
    return problems


def run_case(case, url, account, data, agent):
    share, outside, output = data / "share", data / "outside", data / "output"
    for directory in (share, outside, output, data / "logs"):
        empty(directory)
    build(share, outside)

    file_config = admin(
        "POST",
        "fileconfig/setting",
        {
            "name": f"empros-{case}",
            "paths": url,
            "boost": 1.0,
            "available": "true",
            "num_of_thread": 2,
            "interval_time": 0,
            "sort_order": 1,
            "permissions": "{role}guest",
            "max_access_count": 10000,
        },
    )["id"]
    parameters = [
        f"directories={output}",
        "quote_disabled=false",
        "numOfThreads=1",
        "delete_old_docs=false",
        "time_to_live=52560000",
    ]
    if account:
        admin(
            "POST",
            "fileauth/setting",
            {
                "hostname": "localhost",
                "protocol_scheme": "SAMBA",
                "username": account[0],
                "password": account[1],
                "file_config_id": file_config,
            },
        )
        parameters += [
            "crawler.file.auth=fs",
            "crawler.file.auth.fs.scheme=SAMBA",
            "crawler.file.auth.fs.host=localhost",
            f"crawler.file.auth.fs.username={account[0]}",
            f"crawler.file.auth.fs.password={account[1]}",
        ]
    data_config = admin(
        "POST",
        "dataconfig/setting",
        {
            "name": f"empros-{case}",
            "handler_name": "CsvListDataStore",
            "handler_parameter": "\n".join(parameters),
            "handler_script": "event_type=cell1\nurl=cell2\nrecursive=cell3",
            "boost": 1.0,
            "available": "true",
            "permissions": "{role}guest",
            "sort_order": 1,
        },
    )["id"]
    crawl = create_job(f"empros-{case}-crawl", file_config=file_config)
    load = create_job(f"empros-{case}-load", data_config=data_config)

    clear_index()
    run_job(crawl)
    before = documents()
    if len(before) != files_in(share):
        indexed = "\n".join(sorted(u for u, _ in before)[:10])
        raise RuntimeError(
            f"the file crawler indexed {len(before)} of {files_in(share)} files:\n{indexed}"
        )

    config = agent_config(data, url)
    process = start([str(agent), "run", "-c", str(config)], data / "logs" / f"console-{case}.log")
    try:
        time.sleep(3)
        change(share, outside)
        names = wait_for_list_files(output)
        if process.poll() is not None:
            raise RuntimeError(f"the agent exited with {process.returncode}")
    finally:
        stop(process)
    rows = "".join((output / n).read_text(encoding="utf-8") for n in names)
    (data / "logs" / f"list-{case}.csv").write_text(rows, encoding="utf-8")

    # The URL of one modified file, as Fess indexed it and as the agent wrote it.
    sample = next(
        (u for u, c in before if "original content of 日本語ファイル.txt in mod" in c), "?"
    )
    print(f"  URL in the index: {sample}")
    print(f"  row with that URL: {next((r for r in rows.splitlines() if sample in r), 'none')}")

    run_job(load)
    problems = []
    if list(output.iterdir()):
        problems.append(f"list files left: {[p.name for p in output.iterdir()]}")
    actual = documents()
    clear_index()
    run_job(crawl)
    expected = documents()
    if len(expected) != files_in(share):
        problems.append(f"the file crawler indexed {len(expected)} of {files_in(share)} files")
    problems += compare(actual, expected)
    print(f"  {len(before)} documents before, {len(expected)} expected, {len(actual)} found")
    return len(rows.splitlines()), len(expected), problems


def command(*args):
    result = subprocess.run(args, capture_output=True, text=True, errors="replace")
    if result.returncode != 0:
        raise RuntimeError(f"{args[0]} {args[1]} failed: {result.stdout}{result.stderr}")


def cases(data):
    """(name, URL prefix of the share, needs the account)."""
    path = (data / "share").as_posix()
    if not WINDOWS:
        return [("file", f"file:{path}/", False)]
    return [
        ("file", f"file:/{path}/", False),
        ("unc", f"file:////localhost/{SHARE}/", False),
        ("smb", f"smb://localhost/{SHARE}/", True),
    ]


def main():
    global token
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--fess-version", default="15.10.0")
    parser.add_argument(
        "--work",
        type=Path,
        default=ROOT / "target" / "fess",
        help="where Fess and the test files go; its data folder is removed first",
    )
    parser.add_argument(
        "--agent",
        type=Path,
        default=ROOT / "target" / "release" / ("empros-agent.exe" if WINDOWS else "empros-agent"),
    )
    args = parser.parse_args()
    agent = args.agent.resolve()
    work = args.work.resolve()
    check_free(8080, 9200)
    work.mkdir(parents=True, exist_ok=True)
    data = work / "data"
    shutil.rmtree(data, ignore_errors=True)
    (data / "share").mkdir(parents=True)

    home, engine = setup(args.fess_version, work)

    servers, undo, account, results = [], [], None, []
    try:
        if WINDOWS:
            password = "Fv1!" + secrets.token_hex(4)
            # Only what this run has created is removed afterwards.
            command("net", "user", ACCOUNT, password, "/add")
            undo.append(["net", "user", ACCOUNT, "/delete"])
            account = (ACCOUNT, password)
            command("icacls", str(data), "/grant", f"{ACCOUNT}:(OI)(CI)RX")
            command("net", "share", f"{SHARE}={data / 'share'}", "/grant:Everyone,FULL")
            undo.append(["net", "share", SHARE, "/delete", "/y"])

        environment = dict(os.environ, OPENSEARCH_JAVA_OPTS="-Xms1g -Xmx1g")
        opensearch = (
            ["cmd", "/c", str(engine / "bin" / "opensearch.bat")]
            if WINDOWS
            else ["bash", str(engine / "bin" / "opensearch")]
        )
        # A fixed port: OpenSearch would otherwise move to the next one when it is taken.
        opensearch.append("-Ehttp.port=9200")
        servers.append(start(opensearch, work / "opensearch.out", environment))
        wait_for(f"{ENGINE}/_cluster/health?wait_for_status=yellow&timeout=1s", servers[-1], 300)
        servers.append(start(fess_script(home, "fess"), work / "fess.out"))
        wait_for(f"{FESS}/api/v2/health", servers[-1], 300)
        token = create_token()

        for case, url, needs_account in cases(data):
            print(f"== {case}: {url}", flush=True)
            try:
                result = run_case(case, url, account if needs_account else None, data, agent)
            except Exception as e:  # the other cases still tell something
                result = (0, 0, [f"{type(e).__name__}: {e}"])
            results.append((case, url, *result))
            for problem in result[2][:30]:
                print("  " + problem)
    finally:
        for process in reversed(servers):
            stop(process)
        for step in reversed(undo):
            subprocess.run(step, capture_output=True)

    system = "Windows" if WINDOWS else "Linux"
    summary = [f"### Fess {args.fess_version} on {system}", ""]
    summary += ["| case | url | rows | documents | result |", "|---|---|---|---|---|"]
    for case, url, rows, count, problems in results:
        verdict = f"{len(problems)} problems" if problems else "same as a new crawl"
        summary.append(f"| {case} | `{url}` | {rows} | {count} | {verdict} |")
    for case, _, _, _, problems in results:
        if problems:
            summary += ["", f"**{case}**", "```", *problems[:30], "```"]
    print("\n" + "\n".join(summary))
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write("\n".join(summary) + "\n")
    return 1 if any(problems for *_, problems in results) or not results else 0


if __name__ == "__main__":
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8", errors="replace", line_buffering=True)
    sys.exit(main())
