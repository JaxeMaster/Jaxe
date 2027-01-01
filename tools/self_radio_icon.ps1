# Render the original SVG once at 8x. The player only copies the resulting
# BC7 tile into its in-memory UI archive. Use -Check to verify the checked-in tile.
param([switch]$Check, [string]$Preview)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName WindowsBase, PresentationCore
[xml]$svg = [IO.File]::ReadAllText("$PSScriptRoot\..\docs\self-radio.svg")
$paths = @{}
foreach ($p in $svg.svg.defs.path) { $paths['#' + $p.id] = [Windows.Media.Geometry]::Parse($p.d) }
$visual = [Windows.Media.DrawingVisual]::new()
$dc = $visual.RenderOpen()
$dc.PushTransform([Windows.Media.ScaleTransform]::new(8,8))
$matrix = $svg.svg.g.transform -replace '^matrix\(|\)$',''
$dc.PushTransform([Windows.Media.MatrixTransform]::new([Windows.Media.Matrix]::Parse($matrix)))
function Draw-RadioShape($shape, $style) {
    $brush = [Windows.Media.BrushConverter]::new().ConvertFromString($style.fill)
    $pen = $null
    if ($style.stroke) {
        $pen = [Windows.Media.Pen]::new([Windows.Media.BrushConverter]::new().ConvertFromString($style.stroke), [double]$style.'stroke-width')
        $pen.LineJoin = 'Round'
    }
    $dc.DrawGeometry($brush, $pen, $paths[$shape.href])
}
foreach ($shape in $svg.svg.g.g.use) { Draw-RadioShape $shape $svg.svg.g.g }
foreach ($shape in $svg.svg.g.use) {
    $style = if ($shape.fill) { $shape } else { $svg.svg.g }
    Draw-RadioShape $shape $style
}
$dc.Pop(); $dc.Pop(); $dc.Close()
$bitmap = [Windows.Media.Imaging.RenderTargetBitmap]::new(2048,2048,96,96,[Windows.Media.PixelFormats]::Pbgra32)
$bitmap.Render($visual)
$source = [byte[]]::new(2048*2048*4)
$bitmap.CopyPixels($source,8192,0)
Add-Type -TypeDefinition @'
using System;
public static class RadioTile {
    static void Put(byte[] dst, ref int bit, int value, int count) {
        for (int i=0; i<count; i++, bit++)
            dst[bit>>3] |= (byte)(((value >> i) & 1) << (bit & 7));
    }
    static int Distance(int[,] values, int a, int b) {
        int d = 0;
        for (int c=0; c<4; c++) { int dx=values[a,c]-values[b,c]; d+=dx*dx; }
        return d;
    }
    static readonly int[] weights = {0,4,9,13,17,21,26,30,34,38,43,47,51,55,60,64};
    public static byte[] Encode(byte[] source, byte[] preview) {
        var tile = new byte[65536];
        var pixels = new int[16,4];
        var colors = new int[16,4];
        for (int y=0; y<64; y++) for (int x=0; x<64; x++) {
            // Average premultiplied samples, then restore straight alpha.
            for (int i=0; i<16; i++) {
                int start=(y*4+i/4)*8*2048+(x*4+i%4)*8;
                for (int c=3; c>=0; c--) {
                    int sum=0;
                    for (int v=0; v<8; v++) for (int u=0; u<8; u++)
                        sum+=source[4*(start+2048*v+u)+(c==3 ? 3 : 2-c)];
                    int alpha=pixels[i,3];
                    pixels[i,c]=c==3 ? (sum+32)/64 : alpha==0 ? 0 : Math.Min(255,(sum*255+32*alpha)/(64*alpha));
                }
            }
            // Mode 6 stores two RGBA endpoints and sixteen interpolated levels.
            int a=0, b=0, span=0;
            for (int i=0; i<16; i++) for (int j=0; j<i; j++) {
                int d=Distance(pixels,i,j);
                if (d>span) { span=d; a=i; b=j; }
            }
            if (Distance(pixels,0,a)>Distance(pixels,0,b)) { int tmp=a; a=b; b=tmp; }
            int slot=(y/16*4+x/16)*256+(y&3)+((x&3)<<2)+((y&4)<<2)+((x&4)<<3)+((y&8)<<3)+((x&8)<<4);
            int bit=slot*128;
            Put(tile,ref bit,64,7);
            for (int c=0; c<4; c++) {
                Put(tile,ref bit,pixels[a,c]>>1,7);
                Put(tile,ref bit,pixels[b,c]>>1,7);
                int lo=(pixels[a,c]&254)|(pixels[a,3]&1), hi=(pixels[b,c]&254)|(pixels[b,3]&1);
                for (int k=0; k<16; k++) colors[k,c]=((64-weights[k])*lo+weights[k]*hi+32)>>6;
            }
            Put(tile,ref bit,pixels[a,3],1);
            Put(tile,ref bit,pixels[b,3],1);
            for (int i=0; i<16; i++) {
                int best=0, error=int.MaxValue;
                for (int k=0; k<(i==0 ? 8 : 16); k++) {
                    int d=0;
                    for (int c=0; c<4; c++) { int dx=colors[k,c]-pixels[i,c]; d+=dx*dx; }
                    if (d<error) { best=k; error=d; }
                }
                Put(tile,ref bit,best,i==0 ? 3 : 4);
                int addr=4*((4*y+i/4)*256+4*x+i%4);
                for (int c=0; c<4; c++) preview[addr+(c==3 ? 3 : 2-c)]=(byte)colors[best,c];
            }
        }
        return tile;
    }
}
'@
$rgba = [byte[]]::new(256*256*4)
$tile = [RadioTile]::Encode($source, $rgba)
$path = "$PSScriptRoot\..\crates\jaxe-hle\src\radio\self-radio.bc7"
if ($Check) {
    if (![Collections.StructuralComparisons]::StructuralEqualityComparer.Equals($tile, [IO.File]::ReadAllBytes($path))) { throw 'Self Radio artwork changed' }
} else { [IO.File]::WriteAllBytes($path,$tile) }
if ($Preview) {
    $image = [Windows.Media.Imaging.BitmapSource]::Create(256,256,96,96,[Windows.Media.PixelFormats]::Bgra32,$null,$rgba,1024)
    $encoder = [Windows.Media.Imaging.PngBitmapEncoder]::new()
    $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($image))
    $stream = [IO.File]::Create($Preview)
    try { $encoder.Save($stream) } finally { $stream.Dispose() }
}
