"""Version resolution and detached source trees for the bench builds."""
import hashlib
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]
SCRATCH = Path("/mnt/localssd/capy-bench")


def git(*args, cwd=ROOT, check=True):
    return subprocess.run(["git", *args], cwd=cwd, check=check, capture_output=True, text=True).stdout.strip()


def sha256(path):
    with open(path, "rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def label(version, commit, tagged):
    return version if tagged else "g" + commit[:9]


def resolve(version):
    commit = git("rev-parse", "--verify", f"{version}^{{commit}}")
    name = label(version, commit, bool(git("rev-parse", "--verify", "--quiet", f"refs/tags/{version}", check=False)))
    return dict(version=version, label=name, commit=commit)


def source_tree(target):
    tree = SCRATCH / "src" / target["label"]
    if not tree.exists():
        git("worktree", "add", "--detach", str(tree), target["commit"])
    elif git("rev-parse", "HEAD", cwd=tree) != target["commit"]:
        raise SystemExit(f"{tree} is not at {target['commit']}; remove it with git worktree remove")
    return tree
