# The launcher's tester login (Fluxer) with a stand-in browser and relay. Run with Windows PowerShell or pwsh. Uses one of the
# login's own ports of 127.0.0.1, opens no browser and contacts nothing.
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path "$PSScriptRoot/../release/jaxe.ps1").Path
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$names = 'Invoke-FluxerLogin','Invoke-RelayCall','Get-LoginErrorText','Protect-ReportSecrets'
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $names
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }
$assign = $ast.Find({param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -eq '$LoginPorts'}, $true)
. ([scriptblock]::Create($assign.Extent.Text))
function TL($key, $en) { $en }
function Assert-Login($ok, [string]$case) { if (!$ok) { throw "FAIL $case" }; "PASS $case" }

$offline = Invoke-RelayCall 'GET' 'http://127.0.0.1:1/v1/login' $null '1.0'
Assert-Login (!$offline.ok -and $offline.error -eq 'offline') 'a relay that cannot be reached is an answer, not an exception'

$script:calls = [Collections.ArrayList]::new()
$script:config = [pscustomobject]@{ ok = $true; authorize = 'https://fluxer.test/oauth2/authorize'; client_id = '1500000000000000001' }
function Invoke-RelayCall($method, $url, $body, $version) {
    [void]$script:calls.Add(@{ Method = $method; Url = $url; Body = $body })
    if ($method -eq 'GET') { return $script:config }
    [pscustomobject]@{ ok = $true; key = 'jxt_fx_abcdefghijklmnopqrstuvwxyz012345'; name = 'Karakus#3549' }
}
# The browser: a connection that says nothing, an icon, a forged answer, then Fluxer's.
$browser = {
    param($url, $answer)
    $query = @{}
    foreach ($pair in ([Uri]$url).Query.TrimStart('?').Split('&')) { $k, $v = $pair -split '=', 2; $query[$k] = [Uri]::UnescapeDataString($v) }
    $back = [Uri]$query.redirect_uri
    $ask = {
        param($path)
        $c = New-Object Net.Sockets.TcpClient('127.0.0.1', $back.Port)
        try {
            $st = $c.GetStream()
            $b = [Text.Encoding]::ASCII.GetBytes("GET $path HTTP/1.1`r`nHost: 127.0.0.1`r`n`r`n")
            $st.Write($b, 0, $b.Length)
            (New-Object IO.StreamReader($st, [Text.Encoding]::UTF8)).ReadToEnd()
        } finally { $c.Close() }
    }
    $idle = New-Object Net.Sockets.TcpClient('127.0.0.1', $back.Port)
    try {
        & $ask '/favicon.ico'
        & $ask '/callback?code=forged&state=wrong'
        & $ask "/callback?$answer&state=$($query.state)"
    } finally { $idle.Close() }
}
function Start-Process([string]$FilePath) {
    $script:opened = $FilePath
    if ($script:answer) {
        $script:ps = [powershell]::Create()
        [void]$script:ps.AddScript($browser).AddArgument($FilePath).AddArgument($script:answer)
        $script:seen = $script:ps.BeginInvoke()
    } else { $script:wait.Stop = $true }
}

$script:wait = @{ Stop = $false }
$script:answer = 'code=a%2Bb-1'
$r = Invoke-FluxerLogin 'https://relay.test' '1.0' $LoginPorts $wait 'Close <this> tab'
$pages = @($ps.EndInvoke($seen))
Assert-Login ($r.ok -and $r.name -eq 'Karakus#3549') 'the answer of the relay is returned'
$post = $calls[1]
Assert-Login ($post.Url -eq 'https://relay.test/v1/login' -and $post.Body.code -ceq 'a+b-1') 'only the code with this login''s state is used'
Assert-Login ($pages[0] -like 'HTTP/1.1 404*' -and $pages[1] -like 'HTTP/1.1 404*' -and $pages[2] -like 'HTTP/1.1 200*Close &lt;this&gt; tab') 'the browser gets the closing page, other requests nothing'
$hash = [Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::ASCII.GetBytes($post.Body.verifier))
$challenge = [Convert]::ToBase64String($hash).TrimEnd('=').Replace('+', '-').Replace('/', '_')
Assert-Login ($opened -clike "*&code_challenge=$challenge&code_challenge_method=S256" -and $opened -like '*&scope=identify&*') 'the page asks for identify only, with the S256 challenge of the verifier'
Assert-Login ($opened -notlike "*$($post.Body.verifier)*") 'the verifier stays off the address'
Assert-Login ($post.Body.redirect_uri -in @($LoginPorts | ForEach-Object { "http://127.0.0.1:$_/callback" })) 'the redirect address is a registered one'

$calls.Clear(); $script:answer = 'error=access_denied'
$r = Invoke-FluxerLogin 'https://relay.test' '1.0' $LoginPorts $wait 'x'
[void]$ps.EndInvoke($seen)
Assert-Login ($r.error -eq 'login_denied' -and $calls.Count -eq 1) 'a refusal in the browser asks the relay nothing'

$script:answer = $null
$r = Invoke-FluxerLogin 'https://relay.test' '1.0' $LoginPorts $wait 'x'
Assert-Login ($r.error -eq 'login_stopped') 'closing the window ends the wait'

$held = New-Object Net.Sockets.TcpListener([Net.IPAddress]::Loopback, 0); $held.Start()
try { $r = Invoke-FluxerLogin 'https://relay.test' '1.0' @($held.LocalEndpoint.Port) $wait 'x' } finally { $held.Stop() }
Assert-Login ($r.error -eq 'login_ports') 'taken ports are reported'

$script:config = [pscustomobject]@{ ok = $false; error = 'login_off' }; $script:opened = ''
$r = Invoke-FluxerLogin 'https://relay.test' '1.0' $LoginPorts $wait 'x'
Assert-Login ($r.error -eq 'login_off' -and !$opened) 'a relay without the login opens no browser'

foreach ($why in 'not_tester','login_off','login_ports','bad_login') { if (!(Get-LoginErrorText $why) -or (Get-LoginErrorText $why) -match '\{0\}') { throw "No text for $why" } }
$text = Protect-ReportSecrets "TesterKey=jxt_fx_abcdefghijklmnopqrstuvwxyz012345`nTesterName=Karakus#3549`nseen jxt_fx_abcdefghijklmnopqrstuvwxyz012345"
Assert-Login ($text -notmatch 'abcdef|Karakus') 'the key and the name stay out of reports'
