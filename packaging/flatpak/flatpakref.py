import base64
import pathlib
import sys


def render(key_bytes: bytes, url: str, branch: str, title: str, remote: str) -> str:
    return "\n".join([
        "[Flatpak Ref]",
        "Name=art.capycanvas.CapyCanvas",
        f"Branch={branch}",
        f"Title={title}",
        "IsRuntime=false",
        f"SuggestRemoteName={remote}",
        f"Url={url}",
        "RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo",
        "GPGKey=" + base64.b64encode(key_bytes).decode(),
        "",
    ])


def main() -> None:
    if len(sys.argv) != 7:
        sys.exit("Usage: flatpakref.py KEY URL OUTPUT BRANCH TITLE REMOTE")
    key, url, output, branch, title, remote = sys.argv[1:]
    pathlib.Path(output).write_text(render(pathlib.Path(key).read_bytes(), url, branch, title, remote))


if __name__ == "__main__":
    main()
