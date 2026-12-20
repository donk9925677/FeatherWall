param(
    [string]$Exe = "$PSScriptRoot\..\.publish\FeatherWall-0.8.1\FeatherWall.exe",
    [int]$ColdStarts = 5,
    [switch]$SkipStress,
    [switch]$Scroll,
    [switch]$SavePreview
)
$ErrorActionPreference='Stop'
$root=Join-Path (Split-Path $PSScriptRoot -Parent) '.local\gpu-qa'
New-Item -ItemType Directory -Path $root -Force | Out-Null
if(!('FwSurfaceProbe' -as [type])){
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class FwSurfaceProbe{
    [StructLayout(LayoutKind.Sequential)] public struct Rect{public int X,Y,W,H;}
    [StructLayout(LayoutKind.Sequential)] public struct Point{public int X,Y;}
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string name,string title);
    [DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr h,out int id);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out Rect r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h,ref Point p);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Point p);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h,uint parent);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h,int attr,out int val,int size);
    [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr hwnd);
    [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr hwnd,IntPtr dc);
    [DllImport("gdi32.dll")] static extern uint GetPixel(IntPtr h,int x,int y);
    public static Rect Bounds(int id){
        IntPtr h=FindWindow("FeatherWall.Verify.081",null);
        int pid,cloaked;
        Rect r; Point p=new Point();
        if(h==IntPtr.Zero || GetWindowThreadProcessId(h,out pid)==0 || pid!=id || !IsWindowVisible(h) ||
           DwmGetWindowAttribute(h,14,out cloaked,4)!=0 || cloaked!=0 ||
           !GetClientRect(h,out r) || !ClientToScreen(h,ref p))return new Rect();
        r.X=p.X;r.Y=p.Y;
        p.X+=r.W/2;p.Y+=r.H/2;
        if(GetAncestor(WindowFromPoint(p),2)!=h)return new Rect();
        return r;
    }
    public static int Sample(int id){
        var r=Bounds(id); if(r.W<=0)return -1;
        IntPtr dc=GetDC(IntPtr.Zero);
        try{
            int white=0,valid=0,black=0;
            for(int y=1;y<=3;y++)for(int x=1;x<=4;x++){
                uint c=GetPixel(dc,r.X+x*r.W/5,r.Y+y*r.H/4);
                if(c==0xffffffff)continue;
                valid++;
                if((c&0xf8f8f8)==0xf8f8f8)white++;
                if((c&0xf8f8f8)==0)black++;
            }
            return valid<10?-1:white==valid?1:black==valid?2:0;
        }finally{ReleaseDC(IntPtr.Zero,dc);}
    }
}
'@
}
$oldDpi=[FwSurfaceProbe]::SetThreadDpiAwarenessContext([IntPtr](-4))
$prior=$env:FEATHERWALL_QA
try{
    $cases=@()
    for($n=0;$n -lt $ColdStarts;$n++){$cases+='cold'}
    if(!$SkipStress){$cases+='stress'}
    if($Scroll){$cases+='scroll'}
    foreach($case in $cases){
        $env:FEATHERWALL_QA=Join-Path $root ("{0}-{1}.json" -f $case,[guid]::NewGuid().ToString('N'))
        $watch=[Diagnostics.Stopwatch]::StartNew()
        $p=Start-Process -FilePath $Exe -ArgumentList "--ui-$case" -WindowStyle Normal -PassThru
        $samples=0;$whites=0;$black=0;$first=-1;$captured=$false
        while(!$p.HasExited -and $watch.Elapsed.TotalSeconds -lt 35){
            if($case -eq 'cold'){
                $v=[FwSurfaceProbe]::Sample($p.Id)
                if($v -ge 0){
                    if($samples -eq 0){$first=$watch.ElapsedMilliseconds}
                    $samples++
                    if($v -eq 1){$whites++}
                    if($v -eq 2){$black++}
                }
            }elseif($case -eq 'stress' -and $SavePreview -and !$captured -and $watch.ElapsedMilliseconds -gt 2700){
                $r=[FwSurfaceProbe]::Bounds($p.Id)
                if($r.W -gt 0){
                    $bmp=New-Object System.Drawing.Bitmap($r.W,$r.H)
                    $g=[System.Drawing.Graphics]::FromImage($bmp)
                    try{$g.CopyFromScreen($r.X,$r.Y,0,0,$bmp.Size);$bmp.Save((Join-Path $root 'gallery.png'),[System.Drawing.Imaging.ImageFormat]::Png)}
                    finally{$g.Dispose();$bmp.Dispose()}
                    $captured=$true
                }
            }
            Start-Sleep -Milliseconds 10
        }
        if(!$p.HasExited){$null=$p.CloseMainWindow();throw "Timeout $case"}
        if(!(Test-Path -LiteralPath $env:FEATHERWALL_QA)){throw "No QA report. Exit $($p.ExitCode)"}
        $result=Get-Content $env:FEATHERWALL_QA -Raw -Encoding UTF8 | ConvertFrom-Json
        [pscustomobject]@{case=$case;exit=$p.ExitCode;firstVisibleMs=$first;samples=$samples;white=$whites;black=$black;result=$result}|ConvertTo-Json -Compress -Depth 6
        if($p.ExitCode -ne 0 -or $result.fail -or $result.failed){throw "Failed $case"}
        if($case -eq 'scroll' -and (!$result.hardware -or !$result.motion -or !$result.visible -or $result.step -lt 96)){throw "Incomplete animated scroll test"}
        if($case -eq 'cold' -and ($samples -eq 0 -or $whites -or $black)){throw "No usable startup sample or a blank client area detected"}
        if($case -eq 'stress' -and (!$result.hardware -or !$result.motion -or $result.clicks -lt 46 -or $result.quiet_commits)){throw "Incomplete hardware motion test or unexpected idle commits"}
    }
}finally{
    $env:FEATHERWALL_QA=$prior
    $null=[FwSurfaceProbe]::SetThreadDpiAwarenessContext($oldDpi)
}
