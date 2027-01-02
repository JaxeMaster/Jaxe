//! The layouts of Intel's processors: `Get-IntelModel`.

use std::sync::OnceLock;

use regex::Regex;

/// What Intel ships under a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    pub fast: u32,
    pub efficient: u32,
    pub low_power: u32,
    pub threads: u32,
}

/// Intel ARK's desktop and mobile layouts through Core Ultra Series 3: fast cores, efficient cores, low-power cores,
/// most threads, and the names. Only those that can use a profile. All suffixes stay (12600, 12600K and 12600KF are
/// distinct). The counts are a check on what Windows says, never a substitute for what is enabled.
const LAYOUTS: &str = "\
1 0 4 5 3304
1 4 0 5 i3-L13G4 i5-L16G7
1 4 0 6 i3-1305U
2 0 4 6 5315 5320 5330 7350 7360 Ultra5322 Ultra5332
2 4 0 8 3100U i3-1210U i3-1215U i3-1315U
2 8 0 12 5120U 5220U 7150U 7250U i3-1220P i5-1230U i5-1235U i5-1240U i5-1245U i5-1334U i5-1335U i5-1345U
2 8 0 12 i7-1250U i7-1255U i7-1260U i7-1265U i7-1355U i7-1365U
2 8 2 14 Ultra5125U Ultra5134U Ultra5135U Ultra5225U Ultra5235U Ultra7155U Ultra7164U Ultra7165U Ultra7255U
2 8 2 14 Ultra7265U
2 8 4 14 ArcG3 ArcG3Extreme
4 0 0 8 i3-10100 i3-10100F i3-10100T i3-10105 i3-10105F i3-10105T i3-10300 i3-10300T i3-10305 i3-10305T
4 0 0 8 i3-10320 i3-10325 i3-1120G4 i3-1125G4 i3-12100 i3-12100F i3-12100T i3-12300 i3-12300T i3-13100
4 0 0 8 i3-13100F i3-13100T i3-14100 i3-14100F i3-14100T i5-10200H i5-10210U i5-10210Y i5-10300H i5-1030G4
4 0 0 8 i5-1030G7 i5-10310U i5-10310Y i5-1035G1 i5-1035G4 i5-1035G7 i5-1038NG7 i5-10400H i5-11300H
4 0 0 8 i5-1130G7 i5-11320H i5-1135G7 i5-1140G7 i5-1145G7 i5-1155G7 i5-8250U i5-8257U i5-8259U i5-8260U
4 0 0 8 i5-8265U i5-8269U i5-8279U i5-8300H i5-8305G i5-8350U i5-8365U i5-8400H i5-9300H i5-9300HF
4 0 0 8 i5-9400H i7-10510U i7-10510Y i7-1060G7 i7-10610U i7-1065G7 i7-1068NG7 i7-11370H i7-11375H
4 0 0 8 i7-11390H i7-1160G7 i7-1165G7 i7-1180G7 i7-1185G7 i7-1195G7 i7-6700 i7-6700HQ i7-6700K i7-6700T
4 0 0 8 i7-6770HQ i7-6785R i7-6820HK i7-6820HQ i7-6870HQ i7-6920HQ i7-6970HQ i7-7700 i7-7700HQ i7-7700K
4 0 0 8 i7-7700T i7-7740X i7-7820HK i7-7820HQ i7-7920HQ i7-8550U i7-8557U i7-8559U i7-8565U i7-8569U
4 0 0 8 i7-8650U i7-8665U i7-8705G i7-8706G i7-8709G i7-8809G
4 0 4 8 Ultra5226V Ultra5228V Ultra5236V Ultra5238V Ultra5325 Ultra5335 Ultra7256V Ultra7258V Ultra7266V
4 0 4 8 Ultra7268V Ultra7355 Ultra7365 Ultra9288V
4 4 0 12 5210H i5-12450H i5-12450HX i5-13420H
4 4 4 12 Ultra5336H Ultra5338H
4 8 0 16 5220H i5-1240P i5-12500H i5-1250P i5-12600H i5-12600HX i5-1340P i5-13500H i5-13505H i5-1350P
4 8 0 16 i5-13600H i7-1260P i7-1270P i7-1360P
4 8 2 14 Ultra5225H Ultra5235H
4 8 2 18 Ultra5125H Ultra5135H
4 8 4 16 Ultra7356H Ultra7366H Ultra9386H UltraX7358H UltraX7358HR UltraX7368H UltraX9378H UltraX9388H
6 0 0 12 i5-10400 i5-10400F i5-10400T i5-10500 i5-10500H i5-10500T i5-10505 i5-10600 i5-10600K i5-10600KF
6 0 0 12 i5-10600T i5-11260H i5-11400 i5-11400F i5-11400H i5-11400T i5-11500 i5-11500H i5-11500T i5-11600
6 0 0 12 i5-11600K i5-11600KF i5-11600T i5-12400 i5-12400F i5-12400T i5-12500 i5-12500T i5-12600 i5-12600T
6 0 0 12 i7-10710U i7-10750H i7-10810U i7-10850H i7-11600H i7-7800X i7-8086K i7-8700 i7-8700B i7-8700K
6 0 0 12 i7-8700T i7-8750H i7-8850H i7-9750H i7-9750HF i7-9850H i9-8950HK
6 4 0 10 Ultra5225 Ultra5225F Ultra5225T
6 4 0 16 7240H i5-12600K i5-12600KF i5-13400 i5-13400F i5-13400T i5-13450HX i5-14400 i5-14400F i5-14400T
6 4 0 16 i5-14450HX i7-12650H i7-13620H
6 8 0 14 Ultra5235 Ultra5235A Ultra5235HX Ultra5235T Ultra5235TA Ultra5245 Ultra5245HX Ultra5245K
6 8 0 14 Ultra5245KF Ultra5245T
6 8 0 20 7250H 9270H i5-13500 i5-13500HX i5-13500T i5-13600 i5-13600HX i5-13600K i5-13600KF i5-13600T
6 8 0 20 i5-14500 i5-14500HX i5-14500T i5-14600 i5-14600K i5-14600KF i5-14600T i7-12650HX i7-12700H
6 8 0 20 i7-12800H i7-1280P i7-13650HX i7-13700H i7-13705H i7-1370P i7-13800H i9-12900H i9-12900HK
6 8 0 20 i9-13900H i9-13900HK i9-13905H
6 8 2 16 Ultra7255H Ultra7265H Ultra9285H
6 8 2 22 Ultra7155H Ultra7165H Ultra9185H
6 12 0 18 Ultra5250KFPlus Ultra5250KPlus Ultra7251HX
8 0 0 16 i7-10700 i7-10700F i7-10700K i7-10700KF i7-10700T i7-10870H i7-10875H i7-11700 i7-11700F i7-11700K
8 0 0 16 i7-11700KF i7-11700T i7-11800H i7-11850H i7-7820X i7-9800X i9-10885H i9-10980HK i9-11900 i9-11900F
8 0 0 16 i9-11900H i9-11900K i9-11900KF i9-11900T i9-11950H i9-11980HK i9-9880H i9-9900 i9-9900K i9-9900KF
8 0 0 16 i9-9900KS i9-9900T i9-9980HK
8 4 0 20 i7-12700 i7-12700F i7-12700K i7-12700KF i7-12700T
8 8 0 24 i7-12800HX i7-12850HX i7-13700 i7-13700F i7-13700HX i7-13700K i7-13700KF i7-13700T i7-14650HX
8 8 0 24 i9-12900 i9-12900F i9-12900HX i9-12900K i9-12900KF i9-12900KS i9-12900T i9-12950HX
8 12 0 20 Ultra7255HX Ultra7260K Ultra7265 Ultra7265F Ultra7265HX Ultra7265K Ultra7265KF Ultra7265T
8 12 0 20 Ultra7270HXPlus
8 12 0 28 i7-13850HX i7-14700 i7-14700F i7-14700HX i7-14700K i7-14700KF i7-14700T
8 16 0 24 Ultra7270KPlus Ultra9275HX Ultra9285 Ultra9285HX Ultra9285K Ultra9285T Ultra9290HXPlus
8 16 0 32 i9-13900 i9-13900F i9-13900HX i9-13900K i9-13900KF i9-13900KS i9-13900T i9-13950HX i9-13980HX
8 16 0 32 i9-14900 i9-14900F i9-14900HX i9-14900K i9-14900KF i9-14900KS i9-14900T";

/// `Get-IntelModel`: the layout of a processor by the name Windows gives it.
pub fn model(processor: &str) -> Option<Model> {
    static PATTERNS: OnceLock<[Regex; 5]> = OnceLock::new();
    let [marks, spaces, name, series, filler] = PATTERNS.get_or_init(|| {
        [
            r"(?i)\((R|TM)\)",
            r"\s+",
            r"(?i)\bIntel (?:Core )?((?:i[3579][ -][A-Z0-9]+|(?:Ultra )?X?[3579] (?:Processor )?\d{3}[A-Z]*(?: Plus)?|Arc G3(?: Extreme)?))\b",
            r"(?i)^(i[3579]) ",
            r"(?i)Processor | ",
        ]
        .map(|pattern| Regex::new(pattern).expect("a valid pattern"))
    });
    let label = marks.replace_all(processor, "");
    let label = spaces.replace_all(&label, " ");
    let found = name.captures(label.trim())?;
    let short = series.replace(&found[1], "${1}-");
    find(&filler.replace_all(&short, ""))
}

fn find(name: &str) -> Option<Model> {
    LAYOUTS.lines().find_map(|row| {
        let mut words = row.split(' ');
        let [fast, efficient, low_power, threads] =
            [(); 4].map(|()| words.next().and_then(|n| n.parse().ok()).unwrap_or(0));
        let name = words.find(|word| word.eq_ignore_ascii_case(name))?;
        Some(Model {
            name,
            fast,
            efficient,
            low_power,
            threads,
        })
    })
}

/// Every name of the table, for the comparison with `jaxe.ps1`.
pub fn names() -> impl Iterator<Item = Model> {
    LAYOUTS
        .lines()
        .flat_map(|row| row.split(' ').skip(4))
        .filter_map(find)
}
