[CmdletBinding()]
param(
    [ValidateSet('Install', 'DryRun', 'Start', 'Stop', 'Status', 'Remove')]
    [string]$Action = 'Status',
    [string]$ExePath,
    [string]$ConfigPath,
    [ValidateRange(1, 720)]
    [int]$IntervalMinutes = 10,
    [ValidateNotNullOrEmpty()]
    [string]$TaskName = 'wechat-report-extractor'
)

$ErrorActionPreference = 'Stop'

if ($Action -in @('Install', 'DryRun')) {
    if (-not $ExePath -or -not $ConfigPath) {
        throw 'Install and DryRun require -ExePath and -ConfigPath.'
    }
    $exe = (Get-Item -LiteralPath $ExePath).FullName
    $config = (Get-Item -LiteralPath $ConfigPath).FullName
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf) -or -not (Test-Path -LiteralPath $config -PathType Leaf)) {
        throw 'The application and collector configuration must be files.'
    }
    $arguments = 'run --config "' + $config + '"'
}

switch ($Action) {
    'DryRun' {
        $process = Start-Process -FilePath $exe -ArgumentList ($arguments + ' --dry-run') -Wait -PassThru
        $status = [System.IO.Path]::ChangeExtension($config, 'dry-run.json')
        if (Test-Path -LiteralPath $status) { Get-Content -LiteralPath $status -Encoding UTF8 }
        exit $process.ExitCode
    }
    'Install' {
        $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        $start = (Get-Date).AddMinutes(1).ToString("yyyy-MM-dd'T'HH:mm:ss", [Globalization.CultureInfo]::InvariantCulture)
        $exeXml = [Security.SecurityElement]::Escape($exe)
        $argumentsXml = [Security.SecurityElement]::Escape($arguments)
        $workingDir = [Security.SecurityElement]::Escape((Split-Path -Parent $config))

        $task = @"
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>WeChat Report Extractor Collector</Description></RegistrationInfo>
  <Triggers>
    <TimeTrigger>
      <Repetition><Interval>PT${IntervalMinutes}M</Interval></Repetition>
      <StartBoundary>$start</StartBoundary>
      <Enabled>true</Enabled>
    </TimeTrigger>
  </Triggers>
  <Principals>
    <Principal id="CurrentUser">
      <UserId>$sid</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT20M</ExecutionTimeLimit>
  </Settings>
  <Actions Context="CurrentUser">
    <Exec>
      <Command>$exeXml</Command>
      <Arguments>$argumentsXml</Arguments>
      <WorkingDirectory>$workingDir</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"@
        Register-ScheduledTask -TaskName $TaskName -Xml $task -Force
    }
    'Start' {
        Enable-ScheduledTask -TaskName $TaskName | Out-Null
        Start-ScheduledTask -TaskName $TaskName
    }
    'Stop' {
        Disable-ScheduledTask -TaskName $TaskName | Out-Null
        Stop-ScheduledTask -TaskName $TaskName
    }
    'Status' {
        Get-ScheduledTask -TaskName $TaskName
        Get-ScheduledTaskInfo -TaskName $TaskName
        if ($ConfigPath) {
            $status = [System.IO.Path]::ChangeExtension($ConfigPath, 'status.json')
            if (Test-Path -LiteralPath $status) { Get-Content -LiteralPath $status -Encoding UTF8 }
        }
    }
    'Remove' { Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false }
}
