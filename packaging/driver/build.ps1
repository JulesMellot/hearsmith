# Builds and test-signs the experimental A2DP driver package.
#
#   pwsh packaging/driver/build.ps1 -OutDir <dir> [-Sign]
#
# Output (<dir>): hearsmith_a2dp.inf / .sys / .cat, and with -Sign the
# public certificate hearsmith_a2dp.cer. Signing uses a throw-away
# self-signed certificate created for this build only; its private key is
# deleted at the end, so nobody (including us) can sign anything else with
# it later.
param(
    [Parameter(Mandatory = $true)][string]$OutDir,
    [switch]$Sign,
    [string]$Version = "dev"
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path "$PSScriptRoot/../.."
$driver = Join-Path $root "modules/bt-driver/driver"

# No floating point in kernel mode.
$float = Select-String -Path "$driver/src/*.cpp", "$driver/src/*.h" -Pattern '\b(float|double)\b' |
    Where-Object { $_.Line -notmatch '^\s*(\*|//|/\*)' }
if ($float) { $float; throw "Floating point found in driver sources" }

Push-Location $driver
try {
    nuget restore packages.config -PackagesDirectory packages -NonInteractive
    if ($LASTEXITCODE -ne 0) { throw "nuget restore failed" }
    # Where the WDK tools resolve to (helps when a runner image changes).
    msbuild hearsmith_a2dp.vcxproj /p:Configuration=Release /p:Platform=x64 /nologo `
        -getProperty:TargetPlatformVersion -getProperty:WDK_NuGet -getProperty:WDKContentRoot `
        -getProperty:WDKBinRoot -getProperty:WindowsSDKVersionedBinRoot -getProperty:InfToolPath `
        -getProperty:PlatformToolset -getProperty:VCTargetsPath -getProperty:Processor_Architecture
    msbuild hearsmith_a2dp.vcxproj /m /p:Configuration=Release /p:Platform=x64 /p:RunCodeAnalysis=true /p:CodeAnalysisTreatWarningsAsErrors=true /nologo /v:minimal
    if ($LASTEXITCODE -ne 0) { throw "msbuild failed" }
} finally {
    Pop-Location
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
$built = Join-Path $driver "x64/Release"
$sys = Get-ChildItem $built -Recurse -Filter hearsmith_a2dp.sys | Select-Object -First 1
$inf = Get-ChildItem $built -Recurse -Filter hearsmith_a2dp.inf | Select-Object -First 1
if (-not $sys -or -not $inf) { throw "Build output not found under $built" }
Copy-Item $sys.FullName, $inf.FullName $OutDir

if (-not $Sign) { return }

function Find-Tool($name) {
    $hit = Get-ChildItem (Join-Path $driver "packages") -Recurse -Filter $name -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\x64\\|\\x86\\' } | Select-Object -First 1
    if (-not $hit) {
        $hit = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Recurse -Filter $name -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\x64\\|\\x86\\' } | Sort-Object FullName -Descending | Select-Object -First 1
    }
    if (-not $hit) { throw "$name not found" }
    $hit.FullName
}
$signtool = Find-Tool "signtool.exe"
$inf2cat = Find-Tool "Inf2Cat.exe"

$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=Hearsmith A2DP test signing ($Version)" `
    -CertStoreLocation Cert:\CurrentUser\My -KeyExportPolicy NonExportable -NotAfter (Get-Date).AddYears(10)
try {
    $sysOut = Join-Path $OutDir "hearsmith_a2dp.sys"
    & $signtool sign /fd sha256 /sha1 $cert.Thumbprint /s My $sysOut
    if ($LASTEXITCODE -ne 0) { throw "signing the driver failed" }
    & $inf2cat /driver:$OutDir /os:10_NI_X64 /uselocaltime
    if ($LASTEXITCODE -ne 0) { throw "Inf2Cat failed" }
    & $signtool sign /fd sha256 /sha1 $cert.Thumbprint /s My (Join-Path $OutDir "hearsmith_a2dp.cat")
    if ($LASTEXITCODE -ne 0) { throw "signing the catalog failed" }
    Export-Certificate -Cert $cert -FilePath (Join-Path $OutDir "hearsmith_a2dp.cer") -Type CERT | Out-Null
} finally {
    # Throw the private key away.
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)" -DeleteKey -ErrorAction SilentlyContinue
}
Get-ChildItem $OutDir | Format-Table Name, Length
