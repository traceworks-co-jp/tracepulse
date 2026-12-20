param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('Install', 'Remove')]
    [string]$Action,
    [Parameter(Mandatory = $true)]
    [string]$Program
)

$ErrorActionPreference = 'Stop'
$rules = @(
    @{ Name = 'TracePulse-Community-NetFlow'; Port = 2055 },
    @{ Name = 'TracePulse-Community-IPFIX'; Port = 4739 },
    @{ Name = 'TracePulse-Community-sFlow'; Port = 6343 }
)
foreach ($rule in $rules) {
    $existing = @(Get-NetFirewallRule -All -ErrorAction Stop | Where-Object Name -eq $rule.Name)
    if ($existing.Count -gt 0) {
        foreach ($item in $existing) {
            $filter = $item | Get-NetFirewallApplicationFilter -ErrorAction Stop
            if ($filter.Program -ine $Program) {
                throw "Firewall rule $($rule.Name) belongs to a different program."
            }
        }
        $existing | Remove-NetFirewallRule -ErrorAction Stop
    }
    if ($Action -eq 'Install') {
        New-NetFirewallRule -Name $rule.Name -DisplayName $rule.Name -Direction Inbound `
            -Action Allow -Program $Program -Protocol UDP -LocalPort $rule.Port | Out-Null
    }
}
