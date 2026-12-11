[CmdletBinding()]
param(
    [ValidateSet('health', 'profiles', 'sessions', 'inspect', 'mcp-tools', 'read-report')]
    [string]$Command = 'health',
    [string]$ProfileId,
    [string]$SuccessTitle = '',
    [string]$DataDir,
    [string]$ProtectedReportPath
)

$ErrorActionPreference = 'Stop'
if ($Command -eq 'read-report' -or $ProtectedReportPath) {
    Add-Type -AssemblyName System.Security
    if ($Command -notin @('inspect', 'read-report')) { throw 'Only inspection reports may be saved.' }
    if (!$ProtectedReportPath) { throw 'Specify -ProtectedReportPath.' }
    $ProtectedReportPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ProtectedReportPath)
}
if ($Command -eq 'read-report') {
    $ciphertext = [IO.File]::ReadAllBytes($ProtectedReportPath)
    $plaintext = [Security.Cryptography.ProtectedData]::Unprotect(
        $ciphertext, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)
    [Text.Encoding]::UTF8.GetString($plaintext)
    return
}
if (!$DataDir) { $DataDir = $env:XIYA_DATA_DIR }
if (!$DataDir) { $DataDir = Join-Path $env:LOCALAPPDATA 'XiyaBrowser\data' }
if ($Command -eq 'inspect' -and $ProfileId -cnotmatch '^prof-[A-Za-z0-9-]{1,123}$') {
    throw 'Specify an existing Xiya profile id with -ProfileId.'
}
if ($Command -ne 'health' -and !$env:XIYA_API_TOKEN) {
    throw 'Set XIYA_API_TOKEN using the Xiya local API panel.'
}

Add-Type -AssemblyName System.Net.Http
$transport = [System.Net.Http.HttpClientHandler]::new()
$transport.UseProxy = $false
$transport.AllowAutoRedirect = $false
$client = [System.Net.Http.HttpClient]::new($transport)
$client.Timeout = [TimeSpan]::FromSeconds(4)
$client.MaxResponseContentBufferSize = 4194304

function Invoke-Loopback([string]$Path, [bool]$Authenticate, [object]$Message, [string]$Version) {
    $method = if ($null -ne $Message) { [Net.Http.HttpMethod]::Post } else { [Net.Http.HttpMethod]::Get }
    $request = [Net.Http.HttpRequestMessage]::new($method, "http://127.0.0.1:$port$Path")
    try {
        if ($Authenticate) {
            $request.Headers.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $env:XIYA_API_TOKEN)
        }
        if ($Message) {
            $request.Headers.Add('Accept', 'application/json, text/event-stream')
            if ($Version) { $request.Headers.Add('MCP-Protocol-Version', $Version) }
            $request.Content = [Net.Http.StringContent]::new(
                ($Message | ConvertTo-Json -Depth 8 -Compress), [Text.Encoding]::UTF8, 'application/json')
        }
        $response = $client.SendAsync($request).GetAwaiter().GetResult()
        try {
            if (!$response.IsSuccessStatusCode) {
                $failure = [InvalidOperationException]::new("Xiya HTTP $([int]$response.StatusCode)")
                $failure.Data['HttpStatus'] = [int]$response.StatusCode
                throw $failure
            }
            if ([int]$response.StatusCode -in @(202,204)) { return }
            if ($response.Content.Headers.ContentType.MediaType -ne 'application/json') {
                throw 'Unexpected response format from Xiya.'
            }
            $response.Content.ReadAsStringAsync().GetAwaiter().GetResult() | ConvertFrom-Json
        } finally { $response.Dispose() }
    } finally { $request.Dispose() }
}

try {
    for ($attempt = 0; $attempt -lt 4; $attempt++) {
        try {
            $portValue = (Get-Content -Raw -LiteralPath (Join-Path $DataDir 'api.port')).Trim()
            $descriptor = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $DataDir 'api.endpoint.json') | ConvertFrom-Json
            if ($portValue -notmatch '^\d{1,5}$' -or [int]$portValue -lt 1 -or [int]$portValue -gt 65535 -or
                $descriptor.service -cne 'xiya-browser-local' -or $descriptor.port -ne [int]$portValue -or
                $descriptor.instanceId -notmatch '^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$') {
                throw 'Xiya endpoint discovery is stale or incomplete.'
            }
            $port = [int]$portValue
            $health = Invoke-Loopback '/health' $false
            if (!$health.ok -or $health.data.service -cne $descriptor.service -or
                $health.data.instanceId -cne $descriptor.instanceId) { throw 'Xiya instance identity did not match discovery.' }
            $data = switch ($Command) {
                'health' { $health.data }
                'profiles' { ,(Invoke-Loopback '/api/v1/profiles' $true).data }
                'sessions' { ,(Invoke-Loopback '/api/v1/sessions' $true).data }
                'inspect' { (Invoke-Loopback "/api/v1/profiles/$ProfileId/inspection?successTitle=$([Uri]::EscapeDataString($SuccessTitle))" $true).data }
                'mcp-tools' {
                    $init = Invoke-Loopback '/mcp' $true @{
                        jsonrpc='2.0'; id=1; method='initialize'
                        params=@{ protocolVersion='2025-11-25'; capabilities=@{}; clientInfo=@{name='xiya-powershell'; version='1.0.0'} }
                    }
                    $version = $init.result.protocolVersion
                    if ($init.result.serverInfo.name -cne $descriptor.service -or $version -notin @('2025-11-25','2025-06-18','2025-03-26')) {
                        throw 'Unexpected MCP identity or protocol version.'
                    }
                    Invoke-Loopback '/mcp' $true @{jsonrpc='2.0'; method='notifications/initialized'} $version
                    $tools = Invoke-Loopback '/mcp' $true @{jsonrpc='2.0'; id=2; method='tools/list'} $version
                    if ($tools.error) { throw 'MCP tools/list failed.' }
                    $tools.result
                }
            }
            break
        } catch {
            if ($attempt -eq 3 -or $_.Exception.Data['HttpStatus'] -in @(400,401,403)) { throw }
            Start-Sleep -Milliseconds (150 * [Math]::Pow(2, $attempt))
        }
    }
} finally { $client.Dispose() }

$json = ConvertTo-Json -InputObject $data -Depth 15
if ($ProtectedReportPath) {
    $ciphertext = [Security.Cryptography.ProtectedData]::Protect(
        [Text.Encoding]::UTF8.GetBytes($json), $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)
    [IO.File]::WriteAllBytes($ProtectedReportPath, $ciphertext)
}
$json
