# Embedded verbatim in the uninstaller. Use the OS Windows PowerShell host only
# for the last file, which stays mapped until the interactive process exits.
# No file paths or command text are accepted from a caller.
function Assert-InstallRoot([string] $dir) {
    for ($node = [IO.DirectoryInfo]::new($dir); $node; $node = $node.Parent) {
        if (!$node.Exists -or ($node.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unexpected install root'
        }
    }
}

function Remove-VerifiedUninstaller([string] $Local, [string] $Digest, [string] $Check, [scriptblock] $Commit) {
    $dir = [IO.Path]::Combine($Local, 'Programs', 'iGo-Rewrite')
    if (![IO.Path]::IsPathRooted($Local) -or [IO.Path]::GetFullPath($dir) -cne $dir) {
        throw 'Invalid install location'
    }
    Assert-InstallRoot $dir
    $path = [IO.Path]::Combine($dir, 'Uninstall.exe')
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    if (([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) -or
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
    Assert-InstallRoot $dir
    $original = [IO.File]::ReadAllBytes($path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        if ([BitConverter]::ToString($sha.ComputeHash($original)).Replace('-', '') -cne $Digest) {
            throw 'Uninstaller changed during verification'
        }
    } finally { $sha.Dispose() }
    Remove-Item -LiteralPath $path -ErrorAction Stop
    $removed = $false
    try {
        if (Test-Path -LiteralPath $path) { throw 'The uninstaller is still present' }
        if (!(Get-ChildItem -LiteralPath $dir -Force) -and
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
        $local = [Environment]::GetFolderPath('LocalApplicationData')
        $dir = [IO.Path]::Combine($local, 'Programs', 'iGo-Rewrite')
        $exe = [IO.Path]::Combine($dir, 'Uninstall.exe')
        if ($parent.MainModule.FileName -ine $exe) { throw 'Unexpected parent' }
        $sub = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\iGo-Rewrite'
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($sub, $true)
        if (!$key -or $key.SubKeyCount -ne 0 -or $key.GetValue('InstallLocation') -cne $dir -or
            $key.GetValue('UninstallString') -cne ('"' + $exe + '"') -or
            $key.GetValue('OwnedFiles') -cnotcontains ('Uninstall.exe|' + $env:IGO_DIGEST)) {
            throw 'Invalid installation record'
        }
        $key.Dispose()
        $ready = [Threading.EventWaitHandle]::OpenExisting($env:IGO_READY)
        [void] $ready.Set()
        if (!$parent.WaitForExit(15000) -or $parent.ExitCode -ne 0) { throw 'Removal was interrupted' }
        Remove-VerifiedUninstaller $local $env:IGO_DIGEST $env:IGO_CHECK {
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
