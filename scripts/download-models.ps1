# Fetch OpenDoc + handwriting packs, or copy a local cache into DEST.
# Override with LOCALTEX_MODELS, LOCALTEX_MODELS_REPO, LOCALTEX_MODELS_TAG.
param(
    [Parameter(Position = 0)]
    [string]$Dest = ""
)

$ErrorActionPreference = "Stop"

$Repo = if ($env:LOCALTEX_MODELS_REPO) { $env:LOCALTEX_MODELS_REPO } else { "kenanking/LocalTeX" }
$Tag = if ($env:LOCALTEX_MODELS_TAG) { $env:LOCALTEX_MODELS_TAG } else { "v0.0.0" }
$OpenDocDir = "opendoc_v4layout_qdq_int8_20261219_984de5a"
$HandwritingDir = "handwriting_e10_20260903_cf27b99"
$OpenDocTar = "$OpenDocDir.tar.gz"
$HandwritingTar = "$HandwritingDir.tar.gz"
$Sums = "SHA256SUMS"
$OpenDocLayoutSha256 = "ca81210283fee631839e88b0d5d4bda2dccfb178b86c70c293896df6b58e4d8e"

function Get-DefaultModelsDir {
    if ($env:LOCALAPPDATA) {
        return (Join-Path $env:LOCALAPPDATA "localtex\models")
    }
    return (Join-Path $HOME "AppData\Local\localtex\models")
}

function Test-HasAnyModels([string]$Dir) {
    $opendoc = Test-Path -LiteralPath (Join-Path $Dir "opendoc\layout.onnx") -PathType Leaf
    $hand = Test-Path -LiteralPath (Join-Path $Dir "handwriting\encoder.onnx") -PathType Leaf
    return ($opendoc -or $hand)
}

function Test-CurrentRoot([string]$Dir) {
    $required = @(
        "opendoc\layout.onnx",
        "opendoc\encoder.onnx",
        "opendoc\decoder.onnx",
        "opendoc\unirec_tokenizer_mapping.json",
        "handwriting\encoder.onnx",
        "handwriting\decoder_step.onnx",
        "handwriting\vocab.json",
        "manifest.json"
    )
    foreach ($relative in $required) {
        if (-not (Test-Path -LiteralPath (Join-Path $Dir $relative) -PathType Leaf)) {
            return $false
        }
    }

    try {
        $manifest = Get-Content -LiteralPath (Join-Path $Dir "manifest.json") -Raw | ConvertFrom-Json
        if ($manifest.packs.opendoc -ne $OpenDocDir -or
            $manifest.packs.handwriting -ne $HandwritingDir) {
            return $false
        }
        $actual = (Get-FileHash -LiteralPath (Join-Path $Dir "opendoc\layout.onnx") -Algorithm SHA256).Hash.ToLowerInvariant()
        return ($actual -eq $OpenDocLayoutSha256)
    } catch {
        return $false
    }
}

function Install-StagedModels([string]$Stage, [string]$Dst) {
    if (-not (Test-CurrentRoot $Stage)) {
        throw "localtex: staged model pack failed validation"
    }

    # Keep backups outside the staging directory in case a file lock also blocks rollback.
    $backup = Join-Path $Dst (".backup-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $backup | Out-Null
    $installed = @()
    try {
        foreach ($name in @("opendoc", "handwriting", "manifest.json", $Sums)) {
            $old = Join-Path $Dst $name
            $new = Join-Path $Stage $name
            if (Test-Path -LiteralPath $old) {
                Move-Item -LiteralPath $old -Destination $backup
            }
            if (Test-Path -LiteralPath $new) {
                Move-Item -LiteralPath $new -Destination $Dst
                $installed += $name
            }
        }
    } catch {
        foreach ($name in $installed) {
            Move-Item -LiteralPath (Join-Path $Dst $name) -Destination $Stage
        }
        Get-ChildItem -LiteralPath $backup -Force | Move-Item -Destination $Dst
        Remove-Item -LiteralPath $backup
        throw
    }
    Remove-Item -LiteralPath $backup -Recurse -Force
}

function Test-GhReady {
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
        return $false
    }
    if ($env:GH_TOKEN -or $env:GITHUB_TOKEN) {
        return $true
    }
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        gh auth status 2>$null | Out-Null
        return ($LASTEXITCODE -eq 0)
    } catch {
        return $false
    } finally {
        $ErrorActionPreference = $prev
    }
}

function Get-RemoteFile([string]$Url, [string]$OutFile) {
    $ProgressPreference = "SilentlyContinue"
    $n = 0
    while ($true) {
        $n++
        try {
            Invoke-WebRequest -Uri $Url -OutFile $OutFile -UseBasicParsing
            return
        } catch {
            if ($n -ge 3) { throw }
            Start-Sleep -Seconds 1
        }
    }
}

function Assert-Sha256Sums([string]$Dir, [string]$SumsFile) {
    $required = @($OpenDocTar, $HandwritingTar, "manifest.json")
    $seen = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($raw in Get-Content -LiteralPath $SumsFile) {
        $line = $raw.Trim()
        if (-not $line -or $line.StartsWith("#")) { continue }
        $parts = $line -split "\s+", 2
        if ($parts.Count -ne 2 -or $parts[0] -notmatch "^[0-9a-fA-F]{64}$") {
            throw "localtex: malformed checksum line: $raw"
        }
        $want = $parts[0].ToLowerInvariant()
        $name = $parts[1].Trim().TrimStart("*")
        if ($name -notin $required) {
            throw "localtex: unexpected checksum entry: $name"
        }
        if (-not $seen.Add($name)) {
            throw "localtex: duplicate checksum entry: $name"
        }
        $path = Join-Path $Dir $name
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "localtex: checksum target missing: $name"
        }
        $got = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($got -ne $want) {
            throw "localtex: checksum mismatch for $name"
        }
        Write-Host "${name}: OK"
    }
    foreach ($name in $required) {
        if (-not $seen.Contains($name)) {
            throw "localtex: checksum entry missing: $name"
        }
    }
}

if ($Dest) {
    # keep
} elseif ($env:LOCALTEX_MODELS) {
    $Dest = $env:LOCALTEX_MODELS
} else {
    $Dest = Get-DefaultModelsDir
}

if (Test-CurrentRoot $Dest) {
    Write-Host "localtex: models already in $Dest"
    exit 0
}
if (Test-HasAnyModels $Dest) {
    Write-Host "localtex: ignoring stale or incomplete models in $Dest"
}

$candidates = @()
if ($env:LOCALTEX_MODELS -and ($env:LOCALTEX_MODELS -ne $Dest)) {
    $candidates += $env:LOCALTEX_MODELS
}
$defaultDir = Get-DefaultModelsDir
if ($defaultDir -ne $Dest) {
    $candidates += $defaultDir
}
$Dest = (New-Item -ItemType Directory -Force -Path $Dest).FullName
$work = Join-Path $Dest (".install-" + [guid]::NewGuid().ToString("N"))
$stage = Join-Path $work "new"
New-Item -ItemType Directory -Path $stage -Force | Out-Null
try {
    foreach ($src in $candidates) {
        if (Test-CurrentRoot $src) {
            Write-Host "localtex: copying models from $src -> $Dest"
            foreach ($name in @("opendoc", "handwriting", "manifest.json", $Sums)) {
                $from = Join-Path $src $name
                if (Test-Path -LiteralPath $from) {
                    Copy-Item -LiteralPath $from -Destination $stage -Recurse
                }
            }
            Install-StagedModels $stage $Dest
            exit 0
        }
        if (Test-HasAnyModels $src) {
            Write-Host "localtex: skipping stale or incomplete cache $src"
        }
    }

    if (-not (Get-Command tar -ErrorAction SilentlyContinue)) {
        throw "localtex: missing 'tar'"
    }
    Write-Host "localtex: downloading $Repo@$Tag -> $Dest"
    if (Test-GhReady) {
        gh release download $Tag --repo $Repo --dir $work `
            --pattern $OpenDocTar --pattern $HandwritingTar `
            --pattern $Sums --pattern "manifest.json"
        if ($LASTEXITCODE -ne 0) { throw "localtex: gh release download failed" }
    } else {
        Write-Host "localtex: gh not authenticated; trying public HTTPS (fails if the repo is private)"
        $base = "https://github.com/${Repo}/releases/download/${Tag}"
        Get-RemoteFile "$base/$OpenDocTar" (Join-Path $work $OpenDocTar)
        Get-RemoteFile "$base/$HandwritingTar" (Join-Path $work $HandwritingTar)
        Get-RemoteFile "$base/$Sums" (Join-Path $work $Sums)
        Get-RemoteFile "$base/manifest.json" (Join-Path $work "manifest.json")
    }

    Assert-Sha256Sums $work (Join-Path $work $Sums)

    & tar -xzf (Join-Path $work $OpenDocTar) -C $stage
    if ($LASTEXITCODE -ne 0) { throw "localtex: tar failed for $OpenDocTar" }
    & tar -xzf (Join-Path $work $HandwritingTar) -C $stage
    if ($LASTEXITCODE -ne 0) { throw "localtex: tar failed for $HandwritingTar" }

    Rename-Item -LiteralPath (Join-Path $stage $OpenDocDir) -NewName "opendoc"
    Rename-Item -LiteralPath (Join-Path $stage $HandwritingDir) -NewName "handwriting"
    Move-Item -LiteralPath (Join-Path $work "manifest.json"), (Join-Path $work $Sums) -Destination $stage
    Install-StagedModels $stage $Dest

    foreach ($name in @("current", "ship", $OpenDocDir, $HandwritingDir)) {
        $old = Join-Path $Dest $name
        if (Test-Path -LiteralPath $old) {
            Remove-Item -LiteralPath $old -Recurse -Force
        }
    }
    foreach ($name in @(
            "layout.onnx", "encoder.onnx", "decoder.onnx", "unirec_tokenizer_mapping.json",
            "inktex-encoder.onnx", "inktex-decoder-step.onnx", "inktex-vocab.json"
        )) {
        $old = Join-Path $Dest $name
        if (Test-Path -LiteralPath $old -PathType Leaf) {
            Remove-Item -LiteralPath $old -Force
        }
    }
} finally {
    if (Test-Path -LiteralPath $work) {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}

Write-Host "localtex: OpenDoc ready in $Dest\opendoc ($OpenDocDir)"
Write-Host "localtex: handwriting ready in $Dest\handwriting ($HandwritingDir)"
exit 0
