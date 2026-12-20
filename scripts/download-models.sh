#!/usr/bin/env bash
set -euo pipefail

REPO="${LOCALTEX_MODELS_REPO:-kenanking/LocalTeX}"
TAG="${LOCALTEX_MODELS_TAG:-v0.0.0}"
OPENDOC_DIR="opendoc_v4layout_qdq_int8_20261219_984de5a"
HANDWRITING_DIR="handwriting_e10_20260903_cf27b99"
OPENDOC_TAR="${OPENDOC_DIR}.tar.gz"
HANDWRITING_TAR="${HANDWRITING_DIR}.tar.gz"
SUMS="SHA256SUMS"
OPENDOC_LAYOUT_SHA256="ca81210283fee631839e88b0d5d4bda2dccfb178b86c70c293896df6b58e4d8e"

need() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "localtex: missing '$1'" >&2
    exit 1
  }
}

default_models_dir() {
  case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*)
      echo "${LOCALAPPDATA:-$HOME/AppData/Local}/localtex/models"
      ;;
    *)
      echo "${XDG_DATA_HOME:-$HOME/.local/share}/localtex/models"
      ;;
  esac
}

has_any_models() {
  local dir="$1"
  [[ -f "$dir/opendoc/layout.onnx" ]] || [[ -f "$dir/handwriting/encoder.onnx" ]]
}

is_current_root() {
  local dir="$1"
  local actual
  local required=(
    "opendoc/layout.onnx"
    "opendoc/encoder.onnx"
    "opendoc/decoder.onnx"
    "opendoc/unirec_tokenizer_mapping.json"
    "handwriting/encoder.onnx"
    "handwriting/decoder_step.onnx"
    "handwriting/vocab.json"
    "manifest.json"
  )

  for path in "${required[@]}"; do
    [[ -f "$dir/$path" ]] || return 1
  done
  grep -Eq "\"opendoc\"[[:space:]]*:[[:space:]]*\"${OPENDOC_DIR}\"" \
    "$dir/manifest.json" || return 1
  grep -Eq "\"handwriting\"[[:space:]]*:[[:space:]]*\"${HANDWRITING_DIR}\"" \
    "$dir/manifest.json" || return 1
  read -r actual _ < <(sha256sum "$dir/opendoc/layout.onnx")
  [[ "$actual" == "$OPENDOC_LAYOUT_SHA256" ]]
}

install_staged() {
  local name
  is_current_root "$STAGE" || {
    echo "localtex: staged model pack failed validation" >&2
    exit 1
  }
  for name in opendoc handwriting manifest.json "$SUMS"; do
    if [[ -e "$DEST/$name" ]]; then
      mv -- "$DEST/$name" "$WORKDIR/old/$name"
    fi
    if [[ -e "$STAGE/$name" ]]; then
      mv -- "$STAGE/$name" "$DEST/$name"
      switched+=("$name")
    fi
  done
  installed=1
}

cleanup() {
  local name
  if [[ $installed == 0 ]]; then
    for name in "${switched[@]}"; do
      mv -- "$DEST/$name" "$STAGE/$name"
    done
    for name in opendoc handwriting manifest.json "$SUMS"; do
      if [[ -e "$WORKDIR/old/$name" ]]; then
        mv -- "$WORKDIR/old/$name" "$DEST/$name"
      fi
    done
  fi
  rm -rf -- "$WORKDIR"
}

if [[ -n "${1:-}" ]]; then
  DEST="$1"
elif [[ -n "${LOCALTEX_MODELS:-}" ]]; then
  DEST="$LOCALTEX_MODELS"
else
  DEST="$(default_models_dir)"
fi

need grep
need sha256sum

if is_current_root "$DEST"; then
  echo "localtex: models already in $DEST"
  exit 0
fi
if has_any_models "$DEST"; then
  echo "localtex: ignoring stale or incomplete models in $DEST"
fi

# Keep staging on the destination filesystem so a switch only needs renames.
mkdir -p "$DEST"
WORKDIR="$(mktemp -d "$DEST/.install.XXXXXXXX")"
STAGE="$WORKDIR/new"
installed=0
switched=()
trap cleanup EXIT
mkdir "$STAGE" "$WORKDIR/old"

CANDIDATES=()
if [[ -n "${LOCALTEX_MODELS:-}" && "${LOCALTEX_MODELS}" != "$DEST" ]]; then
  CANDIDATES+=("$LOCALTEX_MODELS")
fi
DEFAULT="$(default_models_dir)"
if [[ "$DEFAULT" != "$DEST" ]]; then
  CANDIDATES+=("$DEFAULT")
fi

for src in "${CANDIDATES[@]}"; do
  if is_current_root "$src"; then
    echo "localtex: copying models from $src → $DEST"
    cp -a "$src/opendoc" "$src/handwriting" "$src/manifest.json" "$STAGE/"
    if [[ -f "$src/$SUMS" ]]; then
      cp "$src/$SUMS" "$STAGE/"
    fi
    install_staged
    exit 0
  fi
  if has_any_models "$src"; then
    echo "localtex: skipping stale or incomplete cache $src"
  fi
done

need tar

download_assets() {
  local dest="$1"
  if command -v gh >/dev/null 2>&1 && {
    [[ -n "${GH_TOKEN:-${GITHUB_TOKEN:-}}" ]] || gh auth status >/dev/null 2>&1
  }; then
    gh release download "$TAG" --repo "$REPO" --dir "$dest" \
      --pattern "$OPENDOC_TAR" --pattern "$HANDWRITING_TAR" \
      --pattern "$SUMS" --pattern "manifest.json"
    return 0
  fi
  local base="https://github.com/${REPO}/releases/download/${TAG}"
  echo "localtex: gh not authenticated; trying public HTTPS (fails if the repo is private)"
  need curl
  curl -fL --retry 3 -o "$dest/$OPENDOC_TAR" "$base/$OPENDOC_TAR"
  curl -fL --retry 3 -o "$dest/$HANDWRITING_TAR" "$base/$HANDWRITING_TAR"
  curl -fL --retry 3 -o "$dest/$SUMS" "$base/$SUMS"
  curl -fL --retry 3 -o "$dest/manifest.json" "$base/manifest.json"
}

echo "localtex: downloading $REPO@$TAG → $DEST"
download_assets "$WORKDIR"

(
  cd "$WORKDIR"
  for file in "$OPENDOC_TAR" "$HANDWRITING_TAR" manifest.json; do
    checksum="$(sha256sum "$file")"
    grep -Fxq "$checksum" "$SUMS" || {
      echo "localtex: checksum missing or incorrect for $file" >&2
      exit 1
    }
  done
)

tar -xzf "$WORKDIR/$OPENDOC_TAR" -C "$STAGE"
tar -xzf "$WORKDIR/$HANDWRITING_TAR" -C "$STAGE"
mv "$STAGE/$OPENDOC_DIR" "$STAGE/opendoc"
mv "$STAGE/$HANDWRITING_DIR" "$STAGE/handwriting"
mv "$WORKDIR/manifest.json" "$WORKDIR/$SUMS" "$STAGE/"
install_staged

rm -rf "$DEST/current" "$DEST/ship" \
  "$DEST/$OPENDOC_DIR" "$DEST/$HANDWRITING_DIR"
rm -f "$DEST"/layout.onnx "$DEST"/encoder.onnx "$DEST"/decoder.onnx \
  "$DEST"/unirec_tokenizer_mapping.json \
  "$DEST"/inktex-encoder.onnx "$DEST"/inktex-decoder-step.onnx \
  "$DEST"/inktex-vocab.json

echo "localtex: OpenDoc ready in $DEST/opendoc ($OPENDOC_DIR)"
ls -lh "$DEST/opendoc"/layout.onnx "$DEST/opendoc"/encoder.onnx \
  "$DEST/opendoc"/decoder.onnx "$DEST/opendoc"/unirec_tokenizer_mapping.json
echo "localtex: handwriting ready in $DEST/handwriting ($HANDWRITING_DIR)"
ls -lh "$DEST/handwriting"/encoder.onnx \
  "$DEST/handwriting"/decoder_step.onnx \
  "$DEST/handwriting"/vocab.json
