# Reads frame-<n>-bytes.txt of a capture made by grab.ps1: per tile program its group count and list, the tile words, and which tiles no
# program draws. usage: tiles_read.py <capture folder> [picture.png out.png]
import re, sys, glob, struct, collections
COLS, ROWS = 40, 23
N = COLS * ROWS
NAME = {'191ecaed66eea3b1':'Cascades','ab5455fc6abb804f':'CascadesAlpha','ce79e9eba7ae0348':'CascadesPPPC','d7db57731ada919b':'CascadesAlphaPPPC',
 'be6ce5d849d51127':'CascadesCB','922e1d0ee1e19a85':'CascadesAlphaCB','20b78ee12ecdb57d':'CascadesCBPPPC','f133e35efed2a48a':'CascadesAlphaCBPPPC',
 '65de113e23fa4fdd':'Misc','466ec41d3f9d24c0':'MiscPPPC','804b342cb4b9d1e9':'MiscCB','56f3bf2d9388e5a7':'MiscCBPPPC','31d703207b51549a':'MiscAlpha',
 'fa0bd10a35bfef3c':'MiscAlphaPPPC','240cb516c1af0bc3':'MiscHair','b4b0427232707598':'MiscHairPPPC','1d44a723bdebbf27':'MiscHairAlpha','abd7a22106898c66':'MiscHairAlphaPPPC'}
f = sorted(glob.glob(sys.argv[1] + '/frame-*-bytes.txt'))[-1]
ops, cur = [], None
view = None
for line in open(f, encoding='utf-8'):
    m = re.match(r'op (\d+) stage (\w+)', line)
    if m:
        cur = {'op': int(m[1]), 'hash': m[2].lower(), 'views': [], 'notes': []}; ops.append(cur); continue
    if cur is None: continue
    m = re.match(r'  (\S.*?) (0x[0-9a-f]+) (\d+) bytes(.*)', line)
    if m:
        view = {'name': m[1], 'addr': int(m[2], 16), 'len': int(m[3]), 'rest': m[4].strip(), 'host': None, 'title': None}; cur['views'].append(view); continue
    m = re.match(r'    (both|title|host)\s+(.*)', line)
    if m and view:
        w = [int(x, 16) for x in m[2].split() if len(x) == 8]
        if m[1] in ('both', 'host'): view['host'] = w
        if m[1] in ('both', 'title'): view['title'] = w
        continue
    if line.startswith('  '): cur['notes'].append(line.strip())
print(f, len(ops), 'dispatches')
buf = None
for o in ops:
    a = [v for v in o['views'] if v['name'].startswith('indirect arguments')]
    args = a[0]['host'] if a and a[0]['host'] else None
    start = [v for v in o['views'] if v['name'].startswith('s1+8 ')]
    print(o['op'], o['hash'], NAME.get(o['hash'], '?'), 'groups', args, 'list start', start[0]['host'][:2] if start and start[0]['host'] else (start[0]['rest'][:60] if start else None))
    big = [v for v in o['views'] if v['name'].startswith('s0+480@')]
    if big:
        words = []
        for v in big:
            words += v['host'] if v['host'] else [None] * (v['len'] // 4)
        o['buf'] = words
        print('   tile buffer:', len(words), 'elements, unread', words.count(None))
import pickle; pickle.dump(ops, open(sys.argv[1] + '/ops.pickle', 'wb'))
