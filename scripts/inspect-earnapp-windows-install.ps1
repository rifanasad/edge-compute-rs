# Read-only audit of the currently running official EarnApp Windows installation.
# It does not create IDs, alter files, make HTTP requests, or print account secrets.
$ErrorActionPreference = "Stop"

$processes = @(
    Get-Process -Name "earnapp" -ErrorAction SilentlyContinue |
        Where-Object { -not [string]::IsNullOrWhiteSpace($_.Path) }
)

if ($processes.Count -ne 1) {
    throw "Expected exactly one running official earnapp.exe process; found $($processes.Count). Start EarnApp and close duplicate instances, then retry."
}

$installDir = Split-Path -Parent $processes[0].Path
if (-not (Test-Path -LiteralPath $installDir -PathType Container)) {
    throw "EarnApp installation directory not found: $installDir"
}

# SdkInstallId.SdkDataDir hashes the exact installDir string as UTF-8 with SHA-1,
# then stores the ID in %ProgramData%\BrightData\<lowercase-hex-sha1>\.
$sha1 = [System.Security.Cryptography.SHA1]::Create()
try {
    $pathBytes = [System.Text.Encoding]::UTF8.GetBytes($installDir)
    $digest = $sha1.ComputeHash($pathBytes)
}
finally {
    $sha1.Dispose()
}
$installDirHash = -join ($digest | ForEach-Object { $_.ToString("x2") })

$brightDataRoot = Join-Path $env:ProgramData "BrightData"
$installIdFile = Join-Path (Join-Path $brightDataRoot $installDirHash) "lum_sdk_install_id"
$settingsFile = Join-Path (Join-Path $env:APPDATA "EarnApp") "earnapp.settings"

if (-not (Test-Path -LiteralPath $installIdFile -PathType Leaf)) {
    throw "The current installation's lum_sdk_install_id was not found: $installIdFile"
}
if (-not (Test-Path -LiteralPath $settingsFile -PathType Leaf)) {
    throw "EarnApp settings file was not found: $settingsFile"
}

$storedId = (Get-Content -LiteralPath $installIdFile -Raw).Trim()
$separator = $storedId.IndexOf(":")
if ($separator -le 0 -or $separator -ne $storedId.Length - 1) {
    throw "The install ID file does not contain the official GUID-plus-colon format; refusing to build a link."
}
$guid = $storedId.Substring(0, $separator)
if ($guid -notmatch "^[0-9a-fA-F]{32}$") {
    throw "The persisted install ID is not exactly 32 hexadecimal characters."
}

$settings = @{}
foreach ($line in (Get-Content -LiteralPath $settingsFile)) {
    $separatorIndex = $line.IndexOf("=")
    if ($separatorIndex -gt 0) {
        $key = $line.Substring(0, $separatorIndex).Trim()
        $value = $line.Substring($separatorIndex + 1).Trim()
        if ($key.Length -gt 0) {
            $settings[$key] = $value
        }
    }
}

function Get-SettingBool([string]$Value) {
    if ([string]::Equals($Value, "true", [StringComparison]::OrdinalIgnoreCase)) {
        return $true
    }
    if ([string]::Equals($Value, "false", [StringComparison]::OrdinalIgnoreCase)) {
        return $false
    }
    return $false
}

$expectedVersion = "1.764.57"
$installedVersion = $settings["install_version"]
$provisioningConfirmed = ($installedVersion -eq $expectedVersion)

$emailPresent = -not [string]::IsNullOrWhiteSpace($settings["email"])
$userIdPresent = -not [string]::IsNullOrWhiteSpace($settings["user_id"])
$accountLinkRecorded = ($emailPresent -and $userIdPresent)

$consent = $null
if ($settings.ContainsKey("consent_choice")) {
    $consent = Get-SettingBool $settings["consent_choice"]
}

if ($settings.ContainsKey("cpu_gpu_paused")) {
    $cpuGpuPaused = Get-SettingBool $settings["cpu_gpu_paused"]
}
elseif (Get-SettingBool $settings["cpu_gpu_consent_choice"]) {
    $cpuGpuPaused = -not (Get-SettingBool $settings["cpu_gpu_active"])
}
else {
    $cpuGpuPaused = $false
}

$localPreconditions = (
    $provisioningConfirmed -and
    $accountLinkRecorded -and
    ($consent -eq $true) -and
    (-not $cpuGpuPaused)
)

[pscustomobject]@{
    device_link_url = "https://earnapp.com/r/sdk-win-$guid"
    app_version = $expectedVersion
    installed_version = $installedVersion
    provisioning_confirmed_for_version = $provisioningConfirmed
    account_link_recorded = $accountLinkRecorded
    cpu_gpu_consent = $consent
    cpu_gpu_paused = $cpuGpuPaused
    local_cpu_gpu_preconditions_met = $localPreconditions
    verification_scope = "local persisted state only; no live worker registration or task acknowledgement is checked"
} | ConvertTo-Json -Depth 3
