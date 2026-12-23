$ErrorActionPreference = 'Stop'
& node (Join-Path $PSScriptRoot 'frontend/scripts/desktop.mjs')
exit $LASTEXITCODE
