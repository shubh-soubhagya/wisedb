# Lambe benchmarks ke liye suraksha (dot-source karo): below-normal priority (child process bhi), battery par
# intezaar, aur datasets ke beech thanda hone ka waqfa.
(Get-Process -Id $PID).PriorityClass = "BelowNormal"

# Battery discharging (status 1) ho to AC lagne tak har minute dekho. Battery na ho to turant aage.
function Wait-AcPower {
    while ((Get-CimInstance Win32_Battery).BatteryStatus -eq 1) {
        Write-Output "battery par hain, AC ka intezaar..."
        Start-Sleep -Seconds 60
    }
}

# Garmi kam karne ko 2 minute ruko, phir power dekho.
function Suspend-ForCooling {
    Start-Sleep -Seconds 120
    Wait-AcPower
}
