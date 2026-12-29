# Embedded verbatim in the uninstaller. Use the OS Windows PowerShell host only
# for the last file, which stays mapped until the interactive process exits.
# The path supplied by the running helper must agree with its installation
# record. Neither registry command text nor the install path is evaluated.
function Assert-InstallRoot([string] $dir) {
    for ($node = [IO.DirectoryInfo]::new($dir); $node; $node = $node.Parent) {
        if (!$node.Exists -or ($node.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unexpected install root'
        }
    }
}

function Assert-InstallLocation([string] $Dir) {
    if ($Dir -cnotmatch '\A[A-Za-z]:\\.' -or
        $Dir.Substring(3) -match '[/:*?"<>|\x00-\x1f]|[. ](\\|\z)|\\\z' -or
        $Dir -match '\\(con|prn|aux|nul|conin\$|conout\$|(com|lpt)[1-9\u00b9\u00b2\u00b3])(\.|\\|\z)' -or
        ![string]::Equals([IO.Path]::GetFullPath($Dir), $Dir) -or
        [IO.DriveInfo]::new([IO.Path]::GetPathRoot($Dir)).DriveType -ne [IO.DriveType]::Fixed) {
        throw 'Invalid install location'
    }
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    $programs = [Environment]::GetFolderPath('Programs', 'DoNotVerify')
    foreach ($protected in @($programs, [IO.Path]::Combine($local, 'iGo', 'rewrite'),
        [IO.Path]::Combine($local, 'iSpace', 'rewrite'))) {
        if (!$protected -or ($Dir + '\').StartsWith($protected + '\', [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Protected install location'
        }
    }
    Assert-InstallRoot $Dir
}

function Read-UninstallRecord([string] $Sub) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($Sub, $true)
    if (!$key) { throw 'Missing installation record' }
    try {
        if ($key.SubKeyCount -ne 0 -or $key.GetValueKind('InstallLocation') -ne 'String' -or
            $key.GetValueKind('UninstallString') -ne 'String' -or $key.GetValueKind('OwnedFiles') -ne 'MultiString') {
            throw 'Invalid installation record'
        }
        $raw = [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames
        return @{
            InstallLocation = $key.GetValue('InstallLocation', $null, $raw)
            UninstallString = $key.GetValue('UninstallString', $null, $raw)
            OwnedFiles = $key.GetValue('OwnedFiles', $null, $raw)
        }
    } finally { $key.Dispose() }
}

function Assert-UninstallRecord([string] $Dir, [string] $Digest, [hashtable] $Record) {
    $command = '"' + [IO.Path]::Combine($Dir, 'Uninstall.exe') + '"'
    $helpers = @($Record.OwnedFiles -match '\AUninstall\.exe\|')
    if ($Digest -cnotmatch '\A[A-F0-9]{64}\z' -or
        ![string]::Equals($Record.InstallLocation, $Dir) -or ![string]::Equals($Record.UninstallString, $command) -or
        $helpers.Count -ne 1 -or ![string]::Equals($helpers[0], 'Uninstall.exe|' + $Digest)) {
        throw 'Invalid installation record'
    }
}

function Remove-VerifiedUninstaller([string] $Dir, [string] $Digest, [scriptblock] $ReadRecord,
    [string] $Check, [scriptblock] $Commit) {
    Assert-InstallLocation $Dir
    Assert-UninstallRecord $Dir $Digest (& $ReadRecord)
    $path = [IO.Path]::Combine($Dir, 'Uninstall.exe')
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $invalid = [IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Directory -bor [IO.FileAttributes]::Offline
    if (([IO.File]::GetAttributes($path) -band $invalid) -or
        !(Get-Acl -LiteralPath $path).GetOwner([Security.Principal.SecurityIdentifier]).Equals($sid) -or
        (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -cne $Digest) {
        throw 'Uninstaller identity changed'
    }
    if ($Check) {
        if ($Check -cnotin '--check-full', '--check-program') { throw 'Unknown verification mode' }
        $options = [Diagnostics.ProcessStartInfo]::new($path, $Check)
        $options.UseShellExecute = $false
        $options.CreateNoWindow = $true
        $options.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
        $verification = [Diagnostics.Process]::Start($options)
        if (!$verification.WaitForExit(15000) -or $verification.ExitCode -ne 0 -or
            (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -cne $Digest) {
            throw 'Post-exit verification failed'
        }
    }
    # Keep only the verified program bytes in memory until both cleanup steps
    # commit. A failed registration removal must leave a working retry entry.
    Assert-InstallRoot $Dir
    Assert-UninstallRecord $Dir $Digest (& $ReadRecord)
    if (([IO.File]::GetAttributes($path) -band $invalid) -or
        !(Get-Acl -LiteralPath $path).GetOwner([Security.Principal.SecurityIdentifier]).Equals($sid)) {
        throw 'Uninstaller identity changed'
    }
    $original = [IO.File]::ReadAllBytes($path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        if ([BitConverter]::ToString($sha.ComputeHash($original)).Replace('-', '') -cne $Digest) {
            throw 'Uninstaller changed during verification'
        }
    } finally { $sha.Dispose() }
    [IO.File]::Delete($path)
    $removed = $false
    try {
        if (Test-Path -LiteralPath $path) { throw 'The uninstaller is still present' }
        # A custom directory can predate iGo. Leave it in place even when empty.
        $programs = [IO.Path]::Combine([Environment]::GetFolderPath('LocalApplicationData'), 'Programs')
        $default = [string]::Equals($dir, [IO.Path]::Combine($programs, 'iGo'), [StringComparison]::OrdinalIgnoreCase) -or
            [string]::Equals($dir, [IO.Path]::Combine($programs, 'iGo-Rewrite'), [StringComparison]::OrdinalIgnoreCase)
        if ($default -and
            !(Get-ChildItem -LiteralPath $dir -Force) -and
            (Get-Acl -LiteralPath $dir).GetOwner([Security.Principal.SecurityIdentifier]).Equals($sid)) {
            [IO.Directory]::Delete($dir, $false)
            $removed = $true
        }
        if ($Commit) { & $Commit }
    } catch {
        if ($removed) {
            Assert-InstallRoot ([IO.Path]::GetDirectoryName($dir))
            [void][IO.Directory]::CreateDirectory($dir)
        }
        Assert-InstallRoot $dir
        if (!(Get-Acl -LiteralPath $dir).GetOwner([Security.Principal.SecurityIdentifier]).Equals($sid)) {
            throw 'Cannot safely restore the retry entry'
        }
        $out = [IO.File]::Open($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        try { $out.Write($original, 0, $original.Length); $out.Flush($true) } finally { $out.Dispose() }
        throw
    }
}

function Complete-CurrentUserRemoval {
    $ErrorActionPreference = 'Stop'
    try {
        Add-Type -AssemblyName System.Windows.Forms
        $parent = [Diagnostics.Process]::GetProcessById([int]$env:IGO_PARENT)
        # Hold the process handle across the ready signal, even when the
        # uninstaller exits before this supervisor reaches WaitForExit.
        [void] $parent.Handle
        # Use the same cross-version resident locks as Setup.cs.
        $lease = [Threading.Mutex]::OpenExisting('Local\iSpace.Resident.iSpace-rewrite')
        $account = [Security.Principal.WindowsIdentity]::GetCurrent().User
        $binary = [byte[]]::new($account.BinaryLength)
        $account.GetBinaryForm($binary, 0)
        $profileLease = [Threading.Mutex]::OpenExisting('Global\iSpace.Resident.iSpace-rewrite.' + [BitConverter]::ToString($binary).Replace('-', ''))
        $dir = $env:IGO_INSTALL
        Assert-InstallLocation $dir
        $exe = [IO.Path]::Combine($dir, 'Uninstall.exe')
        if (![string]::Equals($parent.MainModule.FileName, $exe, [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Unexpected parent'
        }
        $sub = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\iGo-Rewrite'
        $readRecord = { Read-UninstallRecord $sub }
        Assert-UninstallRecord $dir $env:IGO_DIGEST (& $readRecord)
        $ready = [Threading.EventWaitHandle]::OpenExisting($env:IGO_READY)
        [void] $ready.Set()
        if (!$parent.WaitForExit(15000) -or $parent.ExitCode -ne 0) { throw 'Removal was interrupted' }
        Remove-VerifiedUninstaller $dir $env:IGO_DIGEST $readRecord $env:IGO_CHECK {
            Assert-UninstallRecord $dir $env:IGO_DIGEST (& $readRecord)
            [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKey($sub, $false)
            if ([Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($sub)) { throw 'Registry entry remains' }
        }
        $profileLease.Dispose()
        $lease.Dispose()
        [void][Windows.Forms.MessageBox]::Show($env:IGO_FINISHED, 'iGo')
    } catch {
        if ($profileLease) { $profileLease.Dispose() }
        if ($lease) { $lease.Dispose() }
        if ($ready) { [void][Windows.Forms.MessageBox]::Show($env:IGO_FAILED, 'iGo') }
        exit 1
    }
}
