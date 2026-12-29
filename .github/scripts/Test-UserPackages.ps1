# GitHub Windows runners can default to BUILTIN\Administrators as file owner.
# Reproduce a per-user install without relaxing the production ownership checks.
# Run in a dedicated pwsh process and restore its original default on exit.
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true') { throw 'Windows Actions runner required' }

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;

public static class FixtureOwner {
    const int TokenOwner = 4;
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool SetTokenInformation(IntPtr token, int type, ref IntPtr owner, int length);

    public static void Set(WindowsIdentity identity, SecurityIdentifier owner) {
        var bytes = new byte[owner.BinaryLength];
        owner.GetBinaryForm(bytes, 0);
        var sid = Marshal.AllocHGlobal(bytes.Length);
        try {
            Marshal.Copy(bytes, 0, sid, bytes.Length);
            if (!SetTokenInformation(identity.Token, TokenOwner, ref sid, IntPtr.Size))
                throw new Win32Exception(Marshal.GetLastWin32Error());
        } finally {
            Marshal.FreeHGlobal(sid);
        }
    }
}
'@
$identity = [Security.Principal.WindowsIdentity]::GetCurrent([Security.Principal.TokenAccessLevels]'Query, AdjustDefault')
$original = $identity.Owner
$changed = $false
try {
    if (!$original.Equals($identity.User)) {
        Write-Host "Use current user for new test files instead of $original"
        [FixtureOwner]::Set($identity, $identity.User)
        $changed = $true
    }
    $probe = New-TemporaryFile
    try {
        if (!(Get-Acl -LiteralPath $probe.FullName).GetOwner([Security.Principal.SecurityIdentifier]).Equals($identity.User)) {
            throw 'Expected current user to own test files'
        }
    } finally { Remove-Item -LiteralPath $probe.FullName }
    & "$PSScriptRoot/../../src/scripts/Package-Windows.ps1" -Lite -Verify
} finally {
    if ($changed) { [FixtureOwner]::Set($identity, $original) }
    $identity.Dispose()
}
