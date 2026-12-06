@echo off
rem Menu for ic9700-diag. Keep this file next to ic9700-diag.exe and double-click it.
setlocal
cd /d "%~dp0"
title IC-9700 diagnostic
if exist settings.cmd call settings.cmd
rem Asked once, then kept in settings.cmd next to this file.
:askip
if "%RADIO_IP%"=="" set /p RADIO_IP=Radio IP address: 
if "%RADIO_IP%"=="" goto askip
:askuser
if "%ICOM_USER%"=="" set /p ICOM_USER=Radio network user name: 
if "%ICOM_USER%"=="" goto askuser
:askcall
if "%ICOM_CALLSIGN%"=="" set /p ICOM_CALLSIGN=Your callsign: 
if "%ICOM_CALLSIGN%"=="" goto askcall
> settings.cmd echo set "RADIO_IP=%RADIO_IP%"
>> settings.cmd echo set "ICOM_USER=%ICOM_USER%"
>> settings.cmd echo set "ICOM_CALLSIGN=%ICOM_CALLSIGN%"
set /p ICOM_PASSWORD=Radio network password (not saved): 
set "REFL=REF030"
set "MODULE=C"

:menu
echo.
echo ===== IC-9700 diagnostic  (radio %RADIO_IP%, user %ICOM_USER%, reflector %REFL% %MODULE%) =====
echo   1  Radio link: log in over the network and read the radio (30 seconds)
echo   2  Terminal Mode: key up a few times while this runs (2 minutes)
echo   3  Reflector: listen to the reflector (5 minutes)
echo   4  Everything together, reflector audio plays on the radio (5 minutes)
echo   5  Reflector scan: ask a dozen reflectors to answer (10 seconds)
echo   6  Open the logs folder
echo   7  Change radio IP or user name
echo   8  Choose a different reflector or module
echo   9  Quit
set "CHOICE="
set /p CHOICE=Pick a number: 
if "%CHOICE%"=="1" goto step1
if "%CHOICE%"=="2" goto step2
if "%CHOICE%"=="3" goto step3
if "%CHOICE%"=="4" goto step4
if "%CHOICE%"=="5" goto scan
if "%CHOICE%"=="6" goto logs
if "%CHOICE%"=="7" goto reset
if "%CHOICE%"=="8" goto pickrefl
if "%CHOICE%"=="9" exit /b
goto menu

:step1
ic9700-diag.exe radio --radio-ip %RADIO_IP% --user "%ICOM_USER%" --set-dv
goto done
:step2
ic9700-diag.exe terminal --only-radio %RADIO_IP% --seconds 120
goto done
:step3
ic9700-diag.exe reflector --reflector %REFL% --module %MODULE% --seconds 300
goto done
:step4
ic9700-diag.exe all --radio-ip %RADIO_IP% --user "%ICOM_USER%" --set-dv --reflector %REFL% --module %MODULE% --seconds 300
goto done
:pickrefl
set /p REFL=Reflector [%REFL%]: 
set /p MODULE=Module letter [%MODULE%]: 
goto menu
:scan
ic9700-diag.exe scan
goto done
:logs
if not exist ic9700-diag-logs mkdir ic9700-diag-logs
start "" explorer ic9700-diag-logs
goto menu
:reset
del settings.cmd
echo Saved settings cleared. Close this window and double-click the file again.
pause
exit /b

:done
echo.
pause
goto menu
