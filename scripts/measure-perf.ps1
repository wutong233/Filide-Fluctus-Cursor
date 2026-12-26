param(
    [Parameter(Mandatory=$true)][string]$Baseline,
    [Parameter(Mandatory=$true)][string]$Candidate,
    [string]$OutputDir = "target/perf-comparison"
)
$ErrorActionPreference = 'Stop'
$Baseline=(Resolve-Path -LiteralPath $Baseline).Path
$Candidate=(Resolve-Path -LiteralPath $Candidate).Path
$dir=(New-Item -ItemType Directory -Force -Path $OutputDir).FullName
for($i=1;$i -le 3;$i++){
    foreach($pair in @(@('baseline',$Baseline),@('candidate',$Candidate))){
        $label=$pair[0]; $exe=$pair[1]
        $out=Join-Path $dir "$label-$i.json"
        $p=Start-Process -FilePath $exe -ArgumentList @('--perf-probe',('"' + $out + '"')) -WindowStyle Hidden -PassThru -Wait
        if($p.ExitCode -ne 0 -or !(Test-Path -LiteralPath $out)){ throw "Probe failed: $label-$i" }
    }
}
Write-Host "Raw comparison results: $dir"
