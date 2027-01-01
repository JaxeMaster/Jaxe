# Needs FFmpeg and a Windows output endpoint. Plays quiet synthetic stereo tones.
param([string]$Ffmpeg = 'ffmpeg')
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('jaxe-tones-' + [guid]::NewGuid().ToString('N'))
$previous = $env:RADIO_TEST_FILES
$previousMusic = $env:RADIO_TEST_MUSIC
$previousCount = $env:RADIO_TEST_COUNT
$previousMp3 = $env:RADIO_TEST_MP3
$previousLabel = $env:RADIO_TEST_LABEL
try {
    [void][IO.Directory]::CreateDirectory("$root\Album")
    $env:RADIO_TEST_FILES = $root
    $codecs = [ordered]@{
        'test.mp3' = 'libmp3lame'; 'test.flac' = 'flac'; 'test.ogg' = 'libvorbis'
        'test.wav' = 'pcm_s16le'; 'test.aac' = 'aac'; 'aac.m4a' = 'aac'
        'Album\lossless.m4a' = 'alac'; 'Album\test.mp2' = 'mp2'; 'Album\test.oga' = 'libvorbis'
        'Album\test.aiff' = 'pcm_s16be'; 'Album\test.aif' = 'pcm_s16be'
    }
    foreach ($file in $codecs.Keys) {
        & $Ffmpeg -nostdin -loglevel error -f lavfi -i 'aevalsrc=0.15*sin(2*PI*440*t)|0.15*sin(2*PI*660*t):s=44100:d=1' -metadata artist=Probe -metadata title=Signal -c:a $codecs[$file] -threads 1 "$root\$file"
        if ($LASTEXITCODE) { throw "Cannot generate $file" }
    }
    [void][IO.Directory]::CreateDirectory("$root\Linked")
    $shell = New-Object -ComObject WScript.Shell
    foreach ($name in 'Album','Duplicate') {
        $shortcut = $shell.CreateShortcut("$root\Linked\$name.lnk")
        $shortcut.TargetPath = "$root\Album"
        $shortcut.Save()
    }
    $env:RADIO_TEST_MUSIC = "$root\Linked"
    $env:RADIO_TEST_COUNT = '5'
    $env:RADIO_TEST_MP3 = "$root\test.mp3"
    $env:RADIO_TEST_LABEL = 'Probe - Signal'
    & cargo test --locked -p jaxe-hle --lib radio:: -- --include-ignored --test-threads=1 --nocapture
    if ($LASTEXITCODE) { throw 'Local radio tests failed' }
} finally {
    $env:RADIO_TEST_FILES = $previous
    $env:RADIO_TEST_MUSIC = $previousMusic
    $env:RADIO_TEST_COUNT = $previousCount
    $env:RADIO_TEST_MP3 = $previousMp3
    $env:RADIO_TEST_LABEL = $previousLabel
    if ([IO.Path]::GetDirectoryName($root) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and
        [IO.Path]::GetFileName($root) -match '^jaxe-tones-[a-f0-9]{32}$') {
        if ([IO.Directory]::Exists("$root\Linked")) {
            foreach ($name in 'Album','Duplicate') { [IO.File]::Delete("$root\Linked\$name.lnk") }
            [IO.Directory]::Delete("$root\Linked")
        }
        foreach ($file in $codecs.Keys) { [IO.File]::Delete((Join-Path $root $file)) }
        if ([IO.Directory]::Exists("$root\Album")) { [IO.Directory]::Delete("$root\Album") }
        [IO.Directory]::Delete($root)
    }
}
