"""Stage verified, optional arm64 Mandarin recognition files. No runtime downloads."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[3]
DEST = ROOT / "target/desktop-speech"
FIELD_DEST = ROOT / "target/desktop-field"
FIELD_FILES = {
    "llama.zip": (
        "https://github.com/ggml-org/llama.cpp/releases/download/b13642/llama-b13642-xcframework.zip",
        "0cd82107efb6046d85a54ff705bb67be7253c1f1be4997c7bb7f3fe007c3ad13"),
    "LICENSE-llama": (
        "https://raw.githubusercontent.com/ggml-org/llama.cpp/b13642/LICENSE",
        "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d"),
    "field.gguf": (
        "https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF/resolve/6ab461498e2023f6e3c1baea90a8f0fe38ab64d0/Qwen3.5-0.8B-Q4_K_M.gguf",
        "bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517"),
}
QWEN = "csukuangfj2/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25/resolve/68818b2313fe77bd06f6a7c5068ff3ef59d02b8a"
SENSE = "csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07"
FILES = {
    "c-api.h": ("sherpa_onnx/include/sherpa-onnx/c-api/c-api.h",
                "584fab7e0a2e5efc2655fcf181f5949bf2fb506fbec0994c042cdf57b3ed277b"),
    "Frameworks/libonnxruntime.dylib": ("sherpa_onnx/lib/libonnxruntime.dylib",
                                       "b0613d0ae53199a83b05fa48e169211498e9d40d54beaa372068ebe5ec5b0929"),
    "Frameworks/libsherpa-onnx-c-api.dylib": ("sherpa_onnx/lib/libsherpa-onnx-c-api.dylib",
                                             "90cd8573438f4e84134d8930843e7fbb0c99ecd0395021cb4983f78c1a1c99a5"),
    "Speech/Apache-2.0": ("sherpa_onnx-2.0.4.dist-info/licenses/LICENSE",
                              "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"),
    "Speech/ORT-LICENSE": ("onnxruntime/LICENSE",
                           "2f07c72751aed99790b8a4869cf2311df85a860b22ded05fa22803587a48922c"),
    "Speech/ORT-NOTICES": ("onnxruntime/ThirdPartyNotices.txt",
                           "d8696258afcf9df7827a5e01d6b6d55ee9b461b4e82020f5f48242deb9cc2270"),
    "Speech/FunASR-LICENSE": ("https://raw.githubusercontent.com/modelscope/FunASR/main/MODEL_LICENSE",
                              "7dba975a2069691db4992b0592d70828b330d2f8a30a71450f4e152a554e84f8"),
    "Speech/sensevoice.onnx": (f"https://huggingface.co/{SENSE}/model.int8.onnx",
                               "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51"),
    "Speech/sensevoice.txt": (f"https://huggingface.co/{SENSE}/tokens.txt",
                              "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc"),
}
for name, digest in {
    "conv_frontend.onnx": "d22dc4423e0940e49884e903d2ea2f7e5567c14fc1aed97e4e26d6b8f208ef9e",
    "decoder.int8.onnx": "4f6885be5959ae26af3089d38ee7972c5fafbeeb1cf8d5e76eab6d8b61ca5771",
    "encoder.int8.onnx": "60748d3e6744a57c9c91e1b17424a6c2990567e8adceb0783940c03ed98fa9d9",
    "tokenizer/merges.txt": "8831e4f1a044471340f7c0a83d7bd71306a5b867e95fd870f74d0c5308a904d5",
    "tokenizer/tokenizer_config.json": "4942d005604266809309cabc9f4e9cb89ce855d59b14681fdc0e1cc62ea26c4c",
    "tokenizer/vocab.json": "ca10d7e9fb3ed18575dd1e277a2579c16d108e32f27439684afa0e10b1440910",
}.items():
    FILES[f"Speech/{name}"] = (f"https://huggingface.co/{QWEN}/{name}", digest)


def verify(path, digest):
    with path.open("rb") as f:
        checksum = hashlib.sha256()
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            checksum.update(chunk)
    if checksum.hexdigest() != digest:
        raise ValueError(f"Unexpected speech asset: {path.name}")


def prepare(root, site, assets, files):
    for key, (source, digest) in files.items():
        path = root / key
        path.parent.mkdir(parents=True, exist_ok=True)
        if not source.startswith("https://"):
            shutil.copyfile(site / source, path)
        elif assets:
            shutil.copyfile(assets / key.removeprefix("Speech/"), path)
        else:
            subprocess.run(["curl", "--fail", "--location", "--proto", "=https", "--retry", "2",
                            "--max-time", "600", source, "--output", path], check=True)
        verify(path, digest)


def bundle(contents):
    for key, (_, digest) in FILES.items():
        verify(DEST / key, digest)
    # Sign only the two libraries verified above. Preserve the host's
    # hardened runtime and library validation, even for development.
    root = contents / "Resources"
    for key in FILES:
        if key == "c-api.h":
            continue
        path = (root if key.startswith("Speech/") else contents) / key
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(DEST / key, path)
        if path.suffix == ".dylib":
            path.chmod(0o755)
    (root / "Speech/SOURCES").write_text(
        "Alibaba Group, FunASR SenseVoiceSmall. Qwen Team, Qwen3-ASR 0.6B (Apache 2.0). ONNX exports by csukuangfj.\n"
        "sherpa-onnx 2.0.4, k2-fsa. ONNX Runtime, Microsoft.\n"
        + "".join(f"{key}  {source}\n" for key, (source, _) in FILES.items()))
    if FIELD_DEST.is_dir():
        for key, (_, digest) in FIELD_FILES.items():
            verify(FIELD_DEST / key, digest)
        # Extract only the pinned Mac slice. Keep the versioned framework
        # symlinks intact for the loader and for nested signing.
        mac = Path("build-apple/llama.xcframework/macos-arm64_x86_64/llama.framework")
        with tempfile.TemporaryDirectory(dir=contents.parent.parent) as tmp:
            subprocess.run(["/usr/bin/unzip", "-q", FIELD_DEST / "llama.zip",
                            str(mac) + "/*", "-d", tmp], check=True)
            (Path(tmp) / mac).rename(contents / "Frameworks/llama.framework")
        for key in ["field.gguf", "LICENSE-llama"]:
            shutil.copyfile(FIELD_DEST / key, root / "Speech" / key)
        with (root / "Speech/SOURCES").open("a") as sources:
            sources.write("Qwen Team, Qwen3.5-0.8B (Apache 2.0), GGUF Q4_K_M by Unsloth. llama.cpp (MIT).\n")
            for key, (source, _) in FIELD_FILES.items():
                sources.write(f"{key}  {source}\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--site", type=Path, help="site-packages with the pinned Mac wheels")
    mode.add_argument("--field", action="store_true", help="optional on-device field model for the speech pack")
    mode.add_argument("--bundle", type=Path, help="internal build step, offline")
    parser.add_argument("--assets", type=Path, help="use an offline copy of model files and license")
    args = parser.parse_args()
    if args.bundle:
        bundle(args.bundle)
    elif args.field and not DEST.is_dir():
        parser.error("Prepare the speech pack first")
    else:
        dest, files = (FIELD_DEST, FIELD_FILES) if args.field else (DEST, FILES)
        if dest.exists():
            for key, (_, digest) in files.items():
                verify(dest / key, digest)
        else:
            dest.parent.mkdir(exist_ok=True)
            with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
                stage = Path(tmp) / "assets"
                prepare(stage, args.site, args.assets, files)
                stage.rename(dest)
