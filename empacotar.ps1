param(
  [ValidateSet("debug", "release")]
  [string]$Perfil = "debug",
  [string]$Tag = "",
  [switch]$AtualizarCatalogo
)

$ErrorActionPreference = "Stop"
$raiz = Split-Path -Parent $MyInvocation.MyCommand.Path
$binDir = Join-Path $raiz "target\$Perfil"
$dist = Join-Path $raiz "dist"
New-Item -ItemType Directory -Force -Path $dist | Out-Null
Add-Type -AssemblyName System.IO.Compression.FileSystem

$modulos = @(
  @{ pasta = "moldes"; exe = "modulo-moldes.exe" },
  @{ pasta = "sticky-foco-ditado"; exe = "modulo-sticky.exe" },
  @{ pasta = "grafo-codigo"; exe = "modulo-grafo.exe" },
  @{ pasta = "busca-ia-local"; exe = "modulo-busca.exe" }
)

$catalogoPath = Join-Path $raiz "catalogo.json"
$catalogo = if ($AtualizarCatalogo -and (Test-Path $catalogoPath)) {
  Get-Content $catalogoPath -Raw -Encoding UTF8 | ConvertFrom-Json
} else { $null }

foreach ($modulo in $modulos) {
  $origem = Join-Path $raiz $modulo.pasta
  $zip = Join-Path $dist ($modulo.pasta + ".zip")
  if (Test-Path $zip) { Remove-Item -LiteralPath $zip -Force }
  $temp = Join-Path $env:TEMP ("modulo-" + [guid]::NewGuid().ToString("n"))
  New-Item -ItemType Directory -Force -Path $temp | Out-Null
  Copy-Item -LiteralPath (Join-Path $origem "modulo.json") -Destination (Join-Path $temp "modulo.json")
  Copy-Item -LiteralPath (Join-Path $binDir $modulo.exe) -Destination (Join-Path $temp $modulo.exe)
  foreach ($sub in @("skill", "ui")) {
    $subPath = Join-Path $origem $sub
    if (Test-Path $subPath) {
      Copy-Item -LiteralPath $subPath -Destination (Join-Path $temp $sub) -Recurse
    }
  }
  [System.IO.Compression.ZipFile]::CreateFromDirectory($temp, $zip)
  Remove-Item -LiteralPath $temp -Recurse -Force
  $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLower()
  $tamanho = (Get-Item -LiteralPath $zip).Length
  Write-Output "$($modulo.pasta)  $tamanho bytes  $hash"

  if ($catalogo -ne $null) {
    $manifesto = Get-Content (Join-Path $origem "modulo.json") -Raw -Encoding UTF8 | ConvertFrom-Json
    $item = $catalogo.modulos | Where-Object { $_.id -eq $modulo.pasta } | Select-Object -First 1
    if ($item -ne $null) {
      $item.versao = $manifesto.versao
      $item.tamanho_bytes = [int64]$tamanho
      $item.sha256 = $hash
      if ($Tag) {
        $item.url_zip = "https://github.com/EmanuellCarvalhoPires/ai-ecosystem-modulos/releases/download/$Tag/$($modulo.pasta).zip"
      }
    }
  }
}

if ($catalogo -ne $null) {
  $json = $catalogo | ConvertTo-Json -Depth 10
  [System.IO.File]::WriteAllText($catalogoPath, $json + "`n", (New-Object System.Text.UTF8Encoding($false)))
  Write-Output "catalogo.json atualizado."
}
