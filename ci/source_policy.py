"""Protect a source-only public repository. This is not a substitute for pre-push review."""
from pathlib import Path
import re
import subprocess

ALLOWED = re.compile(
    r"^(?:\.gitignore|\.github/workflows/desktop\.yml|Cargo\.(?:toml|lock)|(?:wheel|probe)/Cargo\.toml|"
    r"build\.rs|(?:(?:wheel|probe)/)?src/[\w-]+\.rs|crates/rolan-(?:core|platform|platform-windows|ui)/(?:Cargo\.toml|(?:src|tests)/(?:[\w-]+/)*[\w-]+\.rs)|"
    r"rust-toolchain\.toml|README\.md|docs/[\w-]+\.(?:txt|md)|ci/[\w-]+\.(?:py|ps1))$"
)
SENSITIVE = re.compile(
    rb"(?:-----BEGIN (?:OPENSSH|RSA|EC|DSA|ENCRYPTED)? ?PRIVATE KEY-----|"
    rb"(?:gh[pousr]_|github_pat_)[A-Za-z0-9_]{28,}|AKIA[A-Z0-9]{16}|"
    rb"(?:/Users/|[A-Z]:\\Users\\)(?!Public\b|Default\b)[A-Za-z0-9_.-]+|"
    rb"(?:https?|ssh)://[^\s\"'/:]+:[^\s\"'@]+@)"
)
paths = subprocess.check_output(["git", "ls-files", "-z"]).decode().strip("\0").split("\0")
for path in paths:
    p = Path(path)
    if not ALLOWED.fullmatch(path) or p.is_symlink() or p.stat().st_size > 1024 * 1024:
        raise SystemExit(f"Public source allowlist rejected {path}")
    if SENSITIVE.search(p.read_bytes()):
        raise SystemExit(f"Private material detected in {path}; inspect locally")
print(f"Source-only boundary: {len(paths)} tracked files")
