param(
    [Parameter(Mandatory = $true)]
    [string]$KernelPath
)

$ErrorActionPreference = 'Stop'

# Exact binary signature for FingerprintChromium 148.0.7778.215 TextMetrics::Shuffle fix.
$PatchOffset = [int64]0x0d4d7b06
[byte[]]$Prefix = 0x44, 0x89, 0xf8, 0xf2, 0x48, 0x0f, 0x2a, 0xc8, 0xf2, 0x0f, 0x5e, 0x0d, 0xda, 0x30, 0x36, 0x03
[byte[]]$Unpatched = 0xf2, 0x0f, 0x58, 0x0d, 0x02, 0x4f, 0x23, 0x03, 0xf2, 0x0f, 0x59, 0x0d, 0x2a, 0x94, 0x23, 0x03
[byte[]]$Patched = 0xf2, 0x0f, 0x59, 0x0d, 0x32, 0x94, 0x23, 0x03, 0xf2, 0x0f, 0x58, 0x0d, 0x6a, 0x6f, 0xae, 0x03
[byte[]]$Suffix = 0x4c, 0x89, 0xf1, 0xe8, 0x62, 0xec, 0x0e, 0x01

function Test-BytesEqual {
    param([byte[]]$A, [int]$OffsetA, [byte[]]$B)
    for ($i = 0; $i -lt $B.Length; $i++) {
        if ($A[$OffsetA + $i] -ne $B[$i]) { return $false }
    }
    return $true
}

$Resolved = (Resolve-Path -LiteralPath $KernelPath).Path
$DllPath = $null
if (Test-Path -LiteralPath $Resolved -PathType Leaf) {
    if ([System.IO.Path]::GetFileName($Resolved).Equals('chrome.dll', [System.StringComparison]::OrdinalIgnoreCase)) {
        $DllPath = $Resolved
    } else {
        $DllPath = Join-Path ([System.IO.Path]::GetDirectoryName($Resolved)) 'chrome.dll'
    }
} else {
    $Direct = Join-Path $Resolved 'chrome.dll'
    if (Test-Path -LiteralPath $Direct -PathType Leaf) {
        $DllPath = $Direct
    } else {
        $Found = Get-ChildItem -LiteralPath $Resolved -Filter 'chrome.dll' -File -Recurse | Select-Object -First 1
        if ($Found) {
            $DllPath = $Found.FullName
        }
    }
}

if (-not $DllPath -or -not (Test-Path -LiteralPath $DllPath -PathType Leaf)) {
    throw "chrome.dll not found under: $KernelPath"
}

$Info = Get-Item -LiteralPath $DllPath
if ($Info.Length -lt ($PatchOffset + 40)) {
    throw "chrome.dll is too small ($($Info.Length) bytes) for TextMetrics patch offset: $DllPath"
}

$Buf = New-Object byte[] 40
$ReadStream = [System.IO.File]::Open($DllPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
try {
    [void]$ReadStream.Seek($PatchOffset, [System.IO.SeekOrigin]::Begin)
    $Read = $ReadStream.Read($Buf, 0, 40)
    if ($Read -ne 40) {
        throw "Failed to read 40 bytes at offset 0x{0:x} from $DllPath" -f $PatchOffset
    }
} finally {
    $ReadStream.Dispose()
}

if (-not (Test-BytesEqual $Buf 0 $Prefix) -or -not (Test-BytesEqual $Buf 32 $Suffix)) {
    throw "Unexpected chrome.dll TextMetrics signature at offset 0x{0:x}: $DllPath" -f $PatchOffset
}

if (Test-BytesEqual $Buf 16 $Patched) {
    Write-Host "TextMetrics patch already applied: $DllPath"
    exit 0
}

if (-not (Test-BytesEqual $Buf 16 $Unpatched)) {
    throw "Unexpected unpatched TextMetrics instruction bytes at offset 0x{0:x}: $DllPath" -f $PatchOffset
}

$WriteStream = [System.IO.File]::Open($DllPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
try {
    [void]$WriteStream.Seek($PatchOffset + 16, [System.IO.SeekOrigin]::Begin)
    $WriteStream.Write($Patched, 0, $Patched.Length)
    $WriteStream.Flush($true)
} finally {
    $WriteStream.Dispose()
}

# Re-verify written bytes.
$VerifyBuf = New-Object byte[] 40
$VerifyStream = [System.IO.File]::Open($DllPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)
try {
    [void]$VerifyStream.Seek($PatchOffset, [System.IO.SeekOrigin]::Begin)
    $Read = $VerifyStream.Read($VerifyBuf, 0, 40)
    if ($Read -ne 40) {
        throw "Failed to verify patched chrome.dll bytes: $DllPath"
    }
} finally {
    $VerifyStream.Dispose()
}

if (-not (Test-BytesEqual $VerifyBuf 0 $Prefix) -or -not (Test-BytesEqual $VerifyBuf 16 $Patched) -or -not (Test-BytesEqual $VerifyBuf 32 $Suffix)) {
    throw "TextMetrics patch verification failed after writing: $DllPath"
}

Write-Host "Successfully patched chrome.dll TextMetrics: $DllPath"
