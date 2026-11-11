@echo off
setlocal
where node >nul 2>nul
if errorlevel 1 (
  echo Node.js 20 ou plus est requis dans PATH. Verifiez PATH ou installez-le depuis https://nodejs.org/ puis ouvrez un nouveau terminal.
  exit /b 1
)
node -e "process.exit(Number(process.versions.node.split('.')[0])>=20?0:1)"
if errorlevel 1 (
  echo Node.js 20 ou plus est requis. Mettez Node.js a jour puis ouvrez un nouveau terminal.
  exit /b 1
)
set "PLAYWRIGHT_BROWSERS_PATH=%~dp0export-runtime\browsers"
if "%~1"=="--offline" goto check
where npm.cmd >nul 2>nul
if errorlevel 1 (
  echo npm est absent. Installez la distribution Node.js avec npm, puis relancez ce script.
  exit /b 1
)
call npm.cmd ci --prefix "%~dp0export-runtime" --omit=dev --no-audit --no-fund
if errorlevel 1 (
  echo Installation Playwright en echec. Verifiez le reseau vers registry.npmjs.org et les droits sur ce dossier.
  exit /b 1
)
node "%~dp0export-runtime\node_modules\playwright\cli.js" install chromium
if errorlevel 1 (
  echo Installation Chromium en echec. Verifiez le reseau et les droits sur export-runtime\browsers.
  exit /b 1
)
:check
node "%~dp0export-runtime\check.cjs"
exit /b %errorlevel%
