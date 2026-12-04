@echo off
setlocal
docker compose -f "%~dp0compose.yaml" exec -T trimtab trimtab %*
exit /b %ERRORLEVEL%
