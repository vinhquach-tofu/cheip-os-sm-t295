@echo off
setlocal
set "CHEIP_SENDER=%~f0"
set "CHEIP_TEST="
if /i "%~1"=="test" set "CHEIP_TEST=1"
powershell.exe -NoProfile -Command "$body = [IO.File]::ReadAllText($env:CHEIP_SENDER); & ([scriptblock]::Create(($body -split '(?m)^:PowerShell\r?$',2)[1]))"
set "result=%errorlevel%"
if not defined CHEIP_TEST pause
exit /b %result%
:PowerShell
# The historical filename is kept for the tablet's PC companion links.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -MemberDefinition '[System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool SetProcessDPIAware();' -Name Display -Namespace Cheip
[void][Cheip.Display]::SetProcessDPIAware()
Write-Host 'Cheip USB display - Windows to SM-T295 (TCP 5600)'
Write-Host 'Connect USB, then open Gadgets > PC > Start USB on the tablet.'
Write-Host 'For Extend, install a trusted signed virtual display driver and enable Extend in Windows Display Settings first.'
Write-Host 'Selecting an existing monitor mirrors it. Only the selected display is sent. Press Ctrl+C to end.'
$test = $env:CHEIP_TEST -eq '1'
if (!$test) {
    $screens = [Windows.Forms.Screen]::AllScreens
    for ($i=0; $i -lt $screens.Length; $i++) {
        $s = $screens[$i]
        Write-Host ("{0}: {1} {2} primary={3}" -f ($i+1),$s.DeviceName,$s.Bounds,$s.Primary)
    }
    $choice = Read-Host 'Enter a display number to share, T for a test pattern, or Enter to cancel'
    if (!$choice) { return }
    $test = $choice -eq 'T'
    if (!$test) {
        if ($choice -notmatch '^[1-9][0-9]?$' -or [int]$choice -gt $screens.Length) { throw 'Invalid display number' }
        $screen = $screens[[int]$choice - 1]
        $bounds = $screen.Bounds
        $source = [Drawing.Bitmap]::new($bounds.Width,$bounds.Height)
        $capture = [Drawing.Graphics]::FromImage($source)
    }
}
if ($test) { $width=960; $height=600 } else {
    $ratio = [Math]::Min(1.0, [Math]::Min(960.0 / [Math]::Max($bounds.Width,$bounds.Height),600.0 / [Math]::Min($bounds.Width,$bounds.Height)))
    $width=[int]($bounds.Width*$ratio); $height=[int]($bounds.Height*$ratio)
}
$image = [Drawing.Bitmap]::new($width,$height)
$graphics = [Drawing.Graphics]::FromImage($image)
$jpeg = [IO.MemoryStream]::new()
$tcp = [Net.Sockets.TcpClient]::new()
$tcp.NoDelay = $true
$tcp.SendTimeout = 5000
$tcp.ReceiveTimeout = 5000
try {
    $connecting = $tcp.ConnectAsync('172.16.42.1',5600)
    if (!$connecting.Wait(4000)) { throw 'USB display timed out' }
    $net = $tcp.GetStream()
    foreach ($b in [Text.Encoding]::ASCII.GetBytes("CHEIP-JPEG-1`n")) {
        if ($net.ReadByte() -ne $b) { throw 'Incompatible receiver' }
    }
    Write-Host "Connected: $width x $height, up to 15 fps"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $frames = 0
    while (!$test -or $frames -lt 45) {
        $start = $clock.ElapsedMilliseconds
        if ($test) {
            $graphics.Clear([Drawing.Color]::Navy)
            $graphics.FillRectangle([Drawing.Brushes]::Orange, ($frames*18), 120, 100, 360)
        } else {
            $active = [Windows.Forms.Screen]::AllScreens | Where-Object { $_.DeviceName -eq $screen.DeviceName }
            if (!$active -or !$active.Bounds.Equals($bounds)) { throw 'Display layout changed; select the display again' }
            $capture.CopyFromScreen($bounds.Location, [Drawing.Point]::Empty, $bounds.Size)
            $graphics.DrawImage($source,0,0,$width,$height)
        }
        $jpeg.SetLength(0)
        $image.Save($jpeg,[Drawing.Imaging.ImageFormat]::Jpeg)
        if ($jpeg.Length -gt 1048576) { throw 'Frame too large' }
        $header = [BitConverter]::GetBytes([Net.IPAddress]::HostToNetworkOrder([int]$jpeg.Length))
        $net.Write($header,0,4)
        $net.Write($jpeg.GetBuffer(),0,[int]$jpeg.Length)
        if ($net.ReadByte() -ne 75) { throw 'Tablet stopped receiving' }
        $frames++
        $delay = 67 - ($clock.ElapsedMilliseconds - $start)
        if ($delay -gt 0) { Start-Sleep -Milliseconds $delay }
    }
    Write-Host "Test passed: $frames acknowledged frames in $($clock.ElapsedMilliseconds) ms"
} catch {
    Write-Host 'Check USB data cable, Microsoft UsbNcm Host Device, the 172.16.42.x adapter and Start USB in Gadgets. Use the sender from the same release.'
    throw
} finally {
    foreach ($object in @($tcp,$jpeg,$graphics,$image,$capture,$source)) { if ($object) { $object.Dispose() } }
}
