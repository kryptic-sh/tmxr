#!/usr/bin/env python3
"""Choose which ci.yml check jobs a pull request needs, from its changed files.

Reads the changed paths, one per line, on stdin. Prints one JSON object whose
`jobs` maps each job id in JOBS, and whose `checks` maps each check in CHECKS,
to true (run it) or false (skip it), and writes a Markdown table of the choices
and their reasons to the file named by $GITHUB_STEP_SUMMARY when that is set.

A path no rule below recognises selects everything: a file this script does not
know about is one it cannot prove harmless. `--all REASON` selects everything
without reading stdin (pushes, tags, scheduled and manual runs).
`--self-test` checks the rules against fixed path lists, and the names here
against the ones ci.yml reads.
"""

import json
import os
import re
import subprocess
import sys
import unittest
from fnmatch import fnmatch
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]

# The check jobs this script chooses, in their order in ci.yml, each with the
# checks in it that are chosen on their own. A job runs when it or one of those
# checks is chosen, and the rest of what it does (formatting, clippy, the tests,
# cargo-machete) then runs too.
#
# ci-result fails the run when its needs, minus the event-gated jobs that
# ci.yml's guard step lists apart, differ from these jobs. A new scoped check
# job goes in both places; an event-gated one goes only in ci.yml. A job or a
# step gated on a name missing here would read null and be skipped on every
# event, so --self-test fails when the names ci.yml reads are not these.
JOBS = {
    "linux": [
        "deny", "audit", "pane-holders", "smoke", "leak-guard", "handoff", "socket-acl",
    ],
    "windows": ["pane-holders", "smoke", "leak-guard", "handoff", "pipe-acl"],
    "macos": ["pane-holders", "smoke", "leak-guard", "handoff", "socket-acl"],
    "fuzz-replay": [],
    "test-conpty": [],
    "oracle": [],
}
CHECKS = list(dict.fromkeys(check for checks in JOBS.values() for check in checks))

# What covers the whole workspace: any workspace crate selects it.
WORKSPACE = ["linux", "windows", "macos", "test-conpty", "pane-holders", "leak-guard"]
# What builds and runs the tmxr binary: a crate it is built from selects it.
BINARY_RUNS = ["smoke", "pipe-acl", "socket-acl", "handoff", "oracle"]
# Dependency policy: a crate manifest selects it. The lockfile, which audit
# reads, selects everything.
DEPENDENCY = ["deny"]

# Paths that change what every job builds or how it runs.
EVERYTHING = [
    ".github/*",
    ".cargo/*",
    ".config/*",
    ".gitattributes",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "rustfmt.toml",
    "clippy.toml",
]

# Paths no check job reads. Markdown inside a crate is not here: a crate can
# include it (as tmxr-config does its defaults.toml), so it counts as the crate.
NOTHING = [
    "docs/*",
    "*.md",
    "LICENSE",
    ".editorconfig",
    ".git-blame-ignore-revs",
    ".gitignore",
    # Release packaging: read only by the build and publish jobs, which never
    # run on a pull request.
    "pkg/aur/*",
]

# Paths outside the crates that one job or check reads.
EXTRA = {
    "pkg/windows/*": ["test-conpty"],
    "deny.toml": ["deny"],
}

BINARY = "tmxr-cli"
ORACLE = "tmxr-compat-oracle"


def matches(path, patterns):
    """`dir/*` covers everything under dir; other patterns match the whole
    path, and a pattern without a slash matches a root-level file only."""
    return any(
        path.startswith(p[:-1]) if p.endswith("/*") else fnmatch(path, p)
        for p in patterns
        if "/" in p or "/" not in path
    )


def metadata(manifest):
    out = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1",
         "--manifest-path", str(manifest)],
        check=True, capture_output=True, text=True,
    ).stdout
    return json.loads(out)


def closure(name, deps):
    """`name` and every workspace crate it depends on, directly or not."""
    seen, todo = set(), [name]
    while todo:
        n = todo.pop()
        if n not in seen:
            seen.add(n)
            todo.extend(deps.get(n, ()))
    return seen


def load_workspace():
    """(crate dirs relative to the root, path deps per crate, fuzz's deps)."""
    meta = metadata(ROOT / "Cargo.toml")
    dirs, deps = {}, {}
    for p in meta["packages"]:
        rel = PurePosixPath(Path(p["manifest_path"]).parent.relative_to(ROOT))
        dirs[p["name"]] = str(rel)
        deps[p["name"]] = [d["name"] for d in p["dependencies"] if d.get("path")]
    fuzz = metadata(ROOT / "fuzz" / "Cargo.toml")
    fuzz_deps = set()
    for p in fuzz["packages"]:
        for d in p["dependencies"]:
            if d.get("path"):
                fuzz_deps |= closure(d["name"], deps)
    return dirs, deps, fuzz_deps


def choose(paths, dirs, deps, fuzz_deps):
    """{job or check: [reasons]}; one with no reason is skipped."""
    reasons = {name: [] for name in [*JOBS, *CHECKS]}

    def select(names, why):
        # A chosen check needs the jobs it is a step of.
        jobs = [job for job, checks in JOBS.items() if set(checks) & set(names)]
        for name in [*names, *jobs]:
            if why not in reasons[name]:
                reasons[name].append(why)

    binary = closure(BINARY, deps)
    oracle = binary | closure(ORACLE, deps)
    for path in paths:
        crate = next(
            (c for c, d in sorted(dirs.items(), key=lambda i: -len(i[1]))
             if path.startswith(d + "/")),
            None,
        )
        if matches(path, EVERYTHING):
            select(reasons, f"`{path}` affects every job")
        elif crate:
            why = f"crate `{crate}` changed"
            select(WORKSPACE, why)
            if path == f"{dirs[crate]}/Cargo.toml":
                select(DEPENDENCY, why)
            if crate in binary:
                select(BINARY_RUNS, why)
            elif crate in oracle:
                select(["oracle"], why)
            if crate in fuzz_deps:
                select(["fuzz-replay"], why)
        elif path.startswith("fuzz/"):
            # cargo-machete, in the linux job, walks the directory tree, so it
            # checks fuzz/ too.
            select(["fuzz-replay", "linux"], "`fuzz/` changed")
        elif extra := next((j for p, j in EXTRA.items() if matches(path, [p])), None):
            select(extra, f"`{path}` changed")
        elif matches(path, NOTHING):
            continue
        else:
            select(reasons, f"`{path}` matches no rule")
    return reasons


def summary(reasons, header):
    lines = [
        f"### PR job scope\n\n{header}\n",
        "| job | runs | why | checks left out |",
        "| --- | --- | --- | --- |",
    ]
    for job, checks in JOBS.items():
        why = "; ".join(reasons[job]) or "no changed file is an input of this job"
        left_out = ", ".join(f"`{c}`" for c in checks if not reasons[c]) if reasons[job] else ""
        lines.append(f"| `{job}` | {'yes' if reasons[job] else 'skipped'} | {why} | {left_out} |")
    return "\n".join(lines) + "\n"


def choices(reasons):
    return {
        "jobs": {job: bool(reasons[job]) for job in JOBS},
        "checks": {check: bool(reasons[check]) for check in CHECKS},
    }


class Rules(unittest.TestCase):
    dirs = {
        "tmxr-cli": "apps/tmxr",
        "tmxr-client": "crates/tmxr-client",
        "tmxr-command": "crates/tmxr-command",
        "tmxr-compat-oracle": "crates/tmxr-compat-oracle",
    }
    deps = {
        "tmxr-cli": ["tmxr-client"],
        "tmxr-client": ["tmxr-command"],
        "tmxr-compat-oracle": ["tmxr-command"],
    }
    fuzz = {"tmxr-command"}
    everything = {*JOBS, *CHECKS}

    def run_for(self, *paths):
        r = choose(paths, self.dirs, self.deps, self.fuzz)
        return {name for name, why in r.items() if why}

    def test_docs_only_runs_nothing(self):
        self.assertEqual(
            self.run_for(
                "docs/backlog.md", "README.md", "CHANGELOG.md", ".git-blame-ignore-revs"
            ),
            set(),
        )

    def test_unknown_path_runs_everything(self):
        self.assertEqual(self.run_for("docs/a.md", "scripts/new.sh"), self.everything)

    def test_workflow_and_lockfile_run_everything(self):
        for p in (
            ".github/workflows/ci.yml",
            ".cargo/config.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
        ):
            self.assertEqual(self.run_for(p), self.everything, p)

    def test_shared_crate_runs_its_dependents(self):
        self.assertEqual(
            self.run_for("crates/tmxr-command/src/lib.rs"),
            set(WORKSPACE) | set(BINARY_RUNS) | {"fuzz-replay"},
        )

    def test_crate_markdown_counts_as_the_crate(self):
        self.assertLessEqual(set(WORKSPACE), self.run_for("crates/tmxr-command/README.md"))

    def test_oracle_crate_skips_the_binary_checks(self):
        self.assertEqual(
            self.run_for("crates/tmxr-compat-oracle/tests/corpus.rs"),
            set(WORKSPACE) | {"oracle"},
        )

    def test_binary_only_crate_skips_fuzz(self):
        self.assertNotIn("fuzz-replay", self.run_for("crates/tmxr-client/src/lib.rs"))

    def test_manifest_runs_dependency_policy(self):
        self.assertIn("deny", self.run_for("crates/tmxr-client/Cargo.toml"))
        self.assertNotIn("audit", self.run_for("crates/tmxr-client/Cargo.toml"))
        self.assertNotIn("deny", self.run_for("crates/tmxr-client/src/lib.rs"))

    def test_fuzz_runs_replay_and_the_job_with_machete(self):
        self.assertEqual(
            self.run_for("fuzz/src/lib.rs", "fuzz/Cargo.lock"), {"fuzz-replay", "linux"}
        )

    def test_conpty_script_runs_its_job(self):
        self.assertEqual(self.run_for("pkg/windows/fetch-conpty.sh"), {"test-conpty"})

    def test_a_check_runs_the_job_it_is_a_step_of(self):
        self.assertEqual(self.run_for("deny.toml"), {"linux", "deny"})

    def test_summary_names_the_checks_left_out(self):
        text = summary(choose(["deny.toml"], self.dirs, self.deps, self.fuzz), "h")
        linux = next(line for line in text.splitlines() if line.startswith("| `linux`"))
        self.assertIn("| yes | `deny.toml` changed |", linux)
        self.assertIn("`audit`", linux)
        self.assertNotIn("`deny`", linux)


class Workflow(unittest.TestCase):
    """Each job in ci.yml reads its own choice, and those of its checks here."""

    def test_each_job_reads_the_checks_it_has(self):
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        # The checks each job's steps read. A step defined with `- &name` counts
        # again in every job that has `- *name`.
        read, anchors = {}, {}
        job = anchor = None
        for line in text.splitlines():
            if m := re.fullmatch(r"  ([\w-]+):", line):
                job = m[1]
            elif m := re.match(r"      - (?:([&*])([\w-]+))?", line):
                anchor = m[2] if m[1] == "&" else None
                if m[1] == "*":
                    read.setdefault(job, set()).update(anchors.get(m[2], ()))
            for rest in line.split("fromJSON(needs.changes.outputs.run)")[1:]:
                m = re.match(r"\.(jobs|checks)\['([\w-]+)'\]", rest)
                self.assertIsNotNone(m, line)
                checks = read.setdefault(job, set())
                if m[1] == "jobs":
                    self.assertEqual(m[2], job, "a job is gated on another's choice")
                    continue
                checks.add(m[2])
                if anchor:
                    anchors.setdefault(anchor, set()).add(m[2])
        self.assertEqual(read, {job: set(checks) for job, checks in JOBS.items()})


class Workspace(unittest.TestCase):
    """The real tree, read through cargo metadata as CI reads it."""

    def test_reads_the_crates_and_their_dependencies(self):
        dirs, deps, fuzz_deps = load_workspace()
        self.assertEqual(dirs[BINARY], "apps/tmxr")
        self.assertIn(ORACLE, dirs)
        self.assertIn("tmxr-command", closure(BINARY, deps))
        self.assertIn("tmxr-command", fuzz_deps)
        self.assertNotIn(BINARY, fuzz_deps)


def main():
    args = sys.argv[1:]
    if args == ["--self-test"]:
        result = unittest.main(argv=[sys.argv[0]], exit=False).result
        sys.exit(0 if result.wasSuccessful() else 1)
    if args[:1] == ["--all"] and len(args) == 2:
        reasons = {name: [args[1]] for name in [*JOBS, *CHECKS]}
        header = f"Every job runs: {args[1]}."
    elif not args:
        paths = [line.strip() for line in sys.stdin if line.strip()]
        reasons = choose(paths, *load_workspace())
        header = f"Chosen from the {len(paths)} files this pull request changes."
    else:
        sys.exit("usage: ci-scope.py [--all REASON | --self-test] < changed-paths")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as f:
            f.write(summary(reasons, header))
    print(json.dumps(choices(reasons)))


if __name__ == "__main__":
    main()
