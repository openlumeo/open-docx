"""Record the conditions of the docx head-to-head into results/docx-env.json:
machine, Lumeo commit and CLI version, paper-docx venv packages, LibreOffice image."""

import json
import platform
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # -I drops the script dir
from common import EVALS, REPO, lumeo_bin, run  # noqa: E402
from docx_common import LO_IMAGE, PAPER_DOCX_PY, RESULTS, write_json  # noqa: E402


def sh(*cmd):
    p = run(list(cmd))
    return (p.stdout or p.stderr).strip()


PKGS = "import json, importlib.metadata as m; print(json.dumps(sorted(d.metadata['Name'] + '==' + d.version for d in m.distributions())))"
env = {
    "machine": {
        "os": f"{platform.system()} {platform.release()}",
        "macos": sh("sw_vers", "-productVersion"),
        "arch": platform.machine(),
        "cpu": sh("sysctl", "-n", "machdep.cpu.brand_string"),
        "cores": sh("sysctl", "-n", "hw.ncpu"),
        "memory_bytes": int(sh("sysctl", "-n", "hw.memsize") or 0),
    },
    "lumeo": {
        "git_head": sh("git", "-C", REPO, "rev-parse", "HEAD"),
        "engine_dirty": bool(sh("git", "-C", REPO, "status", "--porcelain", "--", "crates", "vendor", "Cargo.toml", "Cargo.lock")),
        "cli_version": sh(lumeo_bin(), "--version"),
        "binary": str(lumeo_bin().relative_to(REPO)),
        "rustc": sh("rustc", "--version"),
    },
    "paper_docx": {
        "python": sh(PAPER_DOCX_PY, "-I", "-c", "import sys; print(sys.version.split()[0])"),
        "packages": json.loads(sh(PAPER_DOCX_PY, "-I", "-c", PKGS)),
    },
    "paper_office_evals_head": sh("git", "-C", EVALS, "rev-parse", "HEAD"),
    "host_python": sys.version.split()[0],
    "libreoffice": {
        "image": LO_IMAGE,
        "image_id": sh("docker", "image", "inspect", "-f", "{{.Id}}", LO_IMAGE),
        "version": subprocess.run(["docker", "run", "--rm", "--network", "none", LO_IMAGE, "soffice", "--version"],
                                  capture_output=True, text=True).stdout.strip(),
    },
}
write_json(RESULTS / "docx-env.json", env)
print(json.dumps(env["machine"]), env["lumeo"]["cli_version"], env["lumeo"]["git_head"])
