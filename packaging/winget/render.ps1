# Fills the winget manifest templates for one release.
#   pwsh packaging/winget/render.ps1 -Version 0.1.0 -InstallerPath dist/Hearsmith-Setup-0.1.0-x64.exe -OutDir dist/winget
param(
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $InstallerPath,
    [Parameter(Mandatory)] [string] $OutDir,
    [string] $Repository = "JulesMellot/hearsmith"
)
$ErrorActionPreference = "Stop"
$name = Split-Path $InstallerPath -Leaf
$values = @{
    "{{VERSION}}"          = $Version
    "{{DATE}}"             = (Get-Date -Format "yyyy-MM-dd")
    "{{INSTALLER_URL}}"    = "https://github.com/$Repository/releases/download/v$Version/$name"
    "{{INSTALLER_SHA256}}" = (Get-FileHash $InstallerPath -Algorithm SHA256).Hash
    "{{RELEASE_URL}}"      = "https://github.com/$Repository/releases/tag/v$Version"
}
New-Item -ItemType Directory -Force $OutDir | Out-Null
Get-ChildItem (Join-Path $PSScriptRoot "templates") -Filter *.yaml | ForEach-Object {
    $text = Get-Content $_.FullName -Raw
    foreach ($k in $values.Keys) { $text = $text.Replace($k, $values[$k]) }
    Set-Content -Path (Join-Path $OutDir $_.Name) -Value $text -NoNewline -Encoding utf8
}
Write-Host "winget manifests written to $OutDir"
