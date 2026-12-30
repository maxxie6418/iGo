"""Build locally on Windows and macOS, sign together, then publish a verified draft."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parents[1]
PUBLIC = ROOT / "src/desktop/update.pub"
PRIVATE = Path(os.getenv("IGO_UPDATE_KEY", str(Path.home() / ".igo-release/update.key"))).expanduser()
REPO = "maxxie6418/iGo"
API = "https://api.github.com/repos/" + REPO
UPLOAD = "https://uploads.github.com/repos/" + REPO
MANIFEST = "iGo-update.json"
SIGNATURE = "iGo-update.sig"
# RFC 8410 Ed25519 SubjectPublicKeyInfo, followed by the 32 public bytes.
PREFIX = bytes.fromhex("302a300506032b6570032100")
MAX_SIZE = 256 * 1024 * 1024


def require(ok, message):
    if not ok:
        raise ValueError(message)


def capture(*args):
    return subprocess.check_output(args, cwd=ROOT).decode("utf-8").strip()


def openssl(*args):
    exe = os.environ.get("IGO_OPENSSL") or shutil.which("openssl")
    if not exe and os.name == "nt":
        exe = str(Path(os.environ["ProgramFiles"]) / "Git/usr/bin/openssl.exe")
    require(exe, "需要 OpenSSL 3，可用 IGO_OPENSSL 指定其路径")
    return subprocess.check_output([exe, *args], cwd=ROOT)


def public_bytes():
    raw = bytes.fromhex(PUBLIC.read_text("ascii").strip())
    require(len(raw) == 32, "更新公钥格式错误")
    return raw


def init_key():
    require(sys.platform != "win32" or sys.version_info >= (3, 13),
            "Windows 初始化密钥需要 Python 3.13 或更高版本以限制目录权限")
    require(not PUBLIC.exists() and not PRIVATE.exists(), "已存在更新密钥，拒绝覆盖")
    require(not PRIVATE.resolve().is_relative_to(ROOT), "私钥必须保存在仓库外")
    PRIVATE.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    # Create exclusively with user-only permissions. Python 3.13+ also
    # restricts the new parent directory's ACL on Windows.
    with os.fdopen(os.open(PRIVATE, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as key:
        key.write(openssl("genpkey", "-algorithm", "Ed25519"))
    der = openssl("pkey", "-in", PRIVATE, "-pubout", "-outform", "DER")
    require(der.startswith(PREFIX) and len(der) == len(PREFIX) + 32, "无法导出 Ed25519 公钥")
    with PUBLIC.open("x", encoding="ascii") as file:
        print(der[len(PREFIX):].hex(), file=file)
    print(f"公钥 {PUBLIC}\n仅在本机保存私钥，请离线备份 {PRIVATE}")


def verify_signature(path):
    with tempfile.TemporaryDirectory() as tmp:
        key = Path(tmp) / "public.der"
        key.write_bytes(PREFIX + public_bytes())
        openssl("pkeyutl", "-verify", "-pubin", "-keyform", "DER", "-inkey", key,
                "-rawin", "-in", path / MANIFEST, "-sigfile", path / SIGNATURE)


def sign(path, manifest):
    require(PRIVATE.is_file() and not PRIVATE.resolve().is_relative_to(ROOT), "缺少仓库外的更新私钥")
    require(openssl("pkey", "-in", PRIVATE, "-pubout", "-outform", "DER") == PREFIX + public_bytes(),
            "更新私钥与应用内公钥不符")
    (path / MANIFEST).write_bytes(encode(manifest))
    signature = openssl("pkeyutl", "-sign", "-rawin", "-inkey", PRIVATE, "-in", path / MANIFEST)
    (path / SIGNATURE).write_bytes(signature)
    verify_signature(path)


def encode(data):
    return (json.dumps(data, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode()


def info(file):
    require(file.is_file() and not file.is_symlink(), f"缺少普通文件 {file}")
    size = file.stat().st_size
    require(0 < size <= MAX_SIZE, f"附件大小异常 {file}")
    with file.open("rb") as stream:
        sha = hashlib.file_digest(stream, "sha256").hexdigest()
    return dict(name=file.name, size=size, sha256=sha)


def package_names(version):
    base = f"iGo-v{version}-"
    return {
        "windows": [base + "windows-x64-lite-setup.exe", base + "windows-x64-lite-portable.zip"],
        "macos": [base + "macos-universal-lite.zip"],
    }


def workspace(rehearse=False):
    checkout = (ROOT / ".git").exists()
    if not rehearse:
        require(checkout, "正式发版必须使用 Git 工作目录")
        require(not capture("git", "status", "--porcelain", "--untracked-files=normal"),
                "正式构建和发布需干净工作区。调试可执行 build --rehearse")
    meta = json.loads(capture("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1",
                              "--manifest-path", "src/Cargo.toml"))
    version = next(p["version"] for p in meta["packages"] if p["name"] == "igo-desktop")
    require("+" not in version and len(version) < 100, "发布版本不能使用构建元数据或过长标识")
    return dict(product=REPO, version=version, commit=capture("git", "rev-parse", "HEAD") if checkout else None,
                public_key=public_bytes().hex(), rehearsal=rehearse)


def build(dest, context):
    require(sys.platform in ("win32", "darwin"), "请在 Windows x64 或 Mac 本机运行")
    platform = "windows" if sys.platform == "win32" else "macos"
    files = package_names(context["version"])[platform]
    receipt = dest / (platform + ".json")
    require(not any((dest / n).exists() for n in files) and not receipt.exists(),
            "此平台已有产物，请指定新的 --dir 目录")
    dest.mkdir(parents=True, exist_ok=True)

    def run(*args):
        subprocess.run(args, check=True, cwd=ROOT)

    with tempfile.TemporaryDirectory(dir=dest) as tmp:
        if platform == "windows":
            run("pwsh", "-NoProfile", "-File", SCRIPTS / "Build-Windows.ps1", "-Lite")
            run("pwsh", "-NoProfile", "-File", SCRIPTS / "Package-Windows.ps1",
                "-Lite", "-Verify", "-ReleaseDir", tmp)
        else:
            run("cargo", "test", "--manifest-path", "src/Cargo.toml", "--locked", "--release", "--workspace")
            run("bash", SCRIPTS / "Package-Mac.sh", tmp)
        require(workspace(context["rehearsal"]) == context, "构建过程中版本或源码改变")
        assets = [info(Path(tmp) / name) for name in files]
        for name in files:
            (Path(tmp) / name).rename(dest / name)
        receipt.write_bytes(encode(dict(context, assets=assets)))
    print(f"已生成 {platform} 包与本地构建记录 {receipt}")


def collect(dest, context, *, windows_only=False):
    require(not context["rehearsal"], "拒绝发布演练包")
    assets = []
    for platform, names in package_names(context["version"]).items():
        if windows_only and platform != "windows":
            continue
        receipt = json.loads((dest / (platform + ".json")).read_bytes())
        actual = [info(dest / name) for name in names]
        require(receipt == dict(context, assets=actual), f"{platform} 包与源码、密钥或校验记录不符")
        assets.extend(actual)
    return dict(schema=1, product=REPO, commit=context["commit"], version=context["version"], assets=assets)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None  # Never forward the publishing token to a redirect target.


class GitHub:
    def __init__(self):
        self.token = os.getenv("GH_TOKEN") or os.getenv("GITHUB_TOKEN")
        if not self.token and shutil.which("gh"):
            self.token = capture("gh", "auth", "token", "--hostname", "github.com")
        require(self.token, "请先登录 gh 或为当前进程提供 GH_TOKEN")
        self.client = urllib.request.build_opener(NoRedirect)

    def request(self, endpoint, method="GET", data=None, *, file=None, optional=False):
        url = (UPLOAD if file else API) + endpoint
        headers = {"Accept": "application/vnd.github+json", "Authorization": "Bearer " + self.token,
                   "X-GitHub-Api-Version": "2026-03-10",
                   "User-Agent": "iGo-local-release", "Content-Type": "application/json"}
        body = encode(data) if data is not None else None
        if file:
            headers["Content-Type"] = "application/octet-stream"
            headers["Content-Length"] = str(file.stat().st_size)
            body = file.open("rb")
        try:
            req = urllib.request.Request(url, data=body, headers=headers, method=method)
            with self.client.open(req, timeout=180) as response:
                return json.load(response)
        except urllib.error.HTTPError as error:
            if optional and error.code == 404:
                return None
            raise ValueError(f"GitHub {method} {endpoint} 返回 HTTP {error.code}") from None
        finally:
            if file:
                body.close()


def remote_assets(release, files, complete=True):
    remote = {a["name"]: a for a in release["assets"]}
    require(len(remote) == len(release["assets"]) and remote.keys() <= files.keys(), "远端含额外附件")
    for name, item in remote.items():
        require(item["state"] == "uploaded" and item["size"] == files[name]["size"]
                and item.get("digest") == "sha256:" + files[name]["sha256"],
                f"GitHub 附件不完整或与本地不符，拒绝覆盖 {name}")
    if complete:
        require(remote.keys() == files.keys(), "GitHub 附件不完整")
    return remote


def release(gh, dest, manifest, notes, publish=False):
    tag = "v" + manifest["version"]
    preview = "-" in tag
    commit = manifest["commit"]
    files = {a["name"]: a for a in [*manifest["assets"], info(dest / MANIFEST), info(dest / SIGNATURE)]}
    require(gh.request(f"/commits/{commit}")["sha"] == commit, "远端无对应提交")
    ref = gh.request(f"/git/ref/tags/{tag}", optional=True)
    require(not ref or (ref["object"]["type"] == "commit" and ref["object"]["sha"] == commit),
            "同名标签未指向当前提交")
    # Draft releases are visible only to a caller with push access.
    drafts = []
    for page in range(1, 101):
        batch = gh.request(f"/releases?per_page=100&page={page}")
        drafts.extend(item for item in batch if item["tag_name"] == tag)
        if len(batch) < 100:
            break
    else:
        raise ValueError("发布记录过多，无法确认草稿唯一性")
    require(len(drafts) <= 1, "同名发布记录不唯一")
    if drafts:
        draft = drafts[0]
        require(draft["draft"] and draft["target_commitish"] == commit and draft["prerelease"] == preview,
                "此版本已发布或草稿提交、通道不匹配")
        if notes is not None:
            require((draft["body"] or "").replace("\r\n", "\n").strip() == notes.strip(),
                    "远端草稿说明不同，请在 GitHub 中核对后省略 --notes 继续")
    else:
        require(not publish and notes and notes.strip(), "没有匹配的草稿，新建草稿需要 --notes")
        draft = gh.request("/releases", "POST", dict(tag_name=tag, target_commitish=commit,
                           name=f"iGo {tag}", body=notes, draft=True, prerelease=preview))
    endpoint = f"/releases/{int(draft['id'])}"
    existing = remote_assets(draft, files, complete=publish)
    if not publish:
        for name in files:
            if name in existing:
                continue
            print(f"上传 {name}")
            gh.request(f"{endpoint}/assets?name={name}", "POST", file=dest / name)
    checked = gh.request(endpoint)
    require(checked["draft"] and checked["target_commitish"] == commit and checked["tag_name"] == tag
            and checked["prerelease"] == preview, "草稿发生变化，停止操作")
    remote_assets(checked, files)
    if publish:
        require(checked["body"] and checked["body"].strip(), "请补充发布说明")
        require(gh.request(f"/git/ref/tags/{tag}", optional=True) == ref, "标签已发生变化")
        checked = gh.request(endpoint, "PATCH", dict(draft=False, prerelease=preview,
                             make_latest="false" if preview else "legacy"))
        require(not checked["draft"] and checked["tag_name"] == tag, "请核对远端发布状态")
        remote_assets(checked, files)
        require(gh.request(f"/git/ref/tags/{tag}")["object"]["sha"] == commit, "发布后标签提交异常")
    print(("已发布 " if publish else "草稿已校验，请复核发布说明及附件 ") + checked["html_url"])


def main():
    parser = argparse.ArgumentParser(description="本地构建、核验双端更新包并发布到 GitHub Releases")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("init-key", help="首次创建更新密钥，拒绝覆盖")
    for name, help_text in (
        ("build", "在本机构建、测试和打包"), ("verify", "离线复核已签名的双端产物"),
        ("draft", "签名并上传 GitHub 草稿，支持中断重试"), ("publish", "校验并公开指定草稿"),
    ):
        sub = commands.add_parser(name, help=help_text)
        sub.add_argument("--dir", type=Path, help="双端产物汇总目录")
        if name == "build":
            sub.add_argument("--rehearse", action="store_true", help="本机演练，产物不能发布")
        if name != "build":
            sub.add_argument("--windows-only", action="store_true", help="仅发布 Windows 安装版与便携版")
        if name == "draft":
            sub.add_argument("--notes", type=Path, help="新建草稿时的 UTF-8 Markdown 发布说明")
        if name == "publish":
            sub.add_argument("--tag", required=True, help="明确指定要公开的草稿，例如 v1.0.0")
    args = parser.parse_args()
    if args.command == "init-key":
        return init_key()
    rehearsal = getattr(args, "rehearse", False)
    context = workspace(rehearsal)
    tag = "v" + context["version"]
    dest = (args.dir or ROOT / (".tmp" if rehearsal else "releases") / tag).resolve()
    if args.command == "build":
        return build(dest, context)
    manifest = collect(dest, context, windows_only=args.windows_only)
    if args.command == "draft":
        sign(dest, manifest)
        notes = args.notes.read_text("utf-8-sig") if args.notes else None
        return release(GitHub(), dest, manifest, notes)
    require((dest / MANIFEST).read_bytes() == encode(manifest), "本地清单与构建记录不符")
    verify_signature(dest)
    print(f"已验证 {tag} 和清单中的全部附件，提交 {context['commit']}")
    if args.command == "publish":
        require(args.tag == tag, f"请核对当前构建版本 {tag}")
        release(GitHub(), dest, manifest, None, publish=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
        sys.exit(f"发版失败 · {exc}")
