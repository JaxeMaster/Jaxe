import pickle, sys, collections
ops = pickle.load(open(sys.argv[1] + '/ops.pickle', 'rb'))
COLS, ROWS, N = 40, 23, 960
def view(o, n): return next((v for v in o['views'] if v['name'].startswith(n + ' ')), None)
first = ops[0]
buf = first['buf']
later = next(o for o in ops[1:] if 'buf' in o)
starts = view(first, 's1+8')['host']
print('starts/counts', [tuple(starts[i:i+2]) for i in range(0, 50, 2)])
lists = {}
for o in ops:
    args = next(v for v in o['views'] if v['name'].startswith('indirect'))['host'][0]
    c = view(o, 's1+48')
    k = (c['host'] or c['title'])[0] & 31
    st = starts[2 * k]
    items = buf[st:st + args]
    lists[o['hash']] = (k, st, [((w & 255), (w >> 8) & 255, w >> 16) for w in items if w is not None])
    if args: print(o['hash'], 'class', k, 'start', st, 'count', args, 'starts count', starts[2*k+1], 'unread', items.count(None))
words = buf[2 * N:3 * N]
again = later['buf'][2 * N:3 * N]
second = buf[3 * N:4 * N]
drawn = collections.Counter()
by = {}
for h, (k, st, it) in lists.items():
    for x, y, w in it:
        drawn[(y, x)] += 1; by[(y, x)] = (k, w)
print('tiles in lists', len(drawn), 'twice', [t for t, c in drawn.items() if c > 1][:20], 'outside', [t for t in drawn if t[0] >= ROWS or t[1] >= COLS][:20])
bad = [(y, x) for (y, x), (k, w) in by.items() if words[y * COLS + x] is not None and (words[y * COLS + x] & 0xffff) != w]
print('list word differs from tile word now:', len(bad), bad[:12])
G = {None: '?', 'none': '.', 0: 'C', 1: 'M', 2: 'c', 3: 'm', 4: 'A', 5: 'a', 6: 'B', 9: 'P', 10: 'Q', 11: 'q'}
print('classes used', collections.Counter(k for k, w in by.values()))
print('map: . = no program')
for y in range(ROWS):
    print('%2d ' % y + ''.join(chr(65 + by[(y, x)][0]) if (y, x) in by else ('.' if (words[y*COLS+x] or 0) == 0 else '!') for x in range(COLS)))
print('words of the tiles (hex), by value:')
for w, c in collections.Counter(words[:COLS * ROWS]).most_common(40): print('  %s x%d' % ('None' if w is None else '%06x' % w, c))
print('changed by the draws (bit 14 etc.):', collections.Counter((a ^ b) for a, b in zip(words, again) if a is not None and b is not None and a != b).most_common(10))
pickle.dump((words, again, second, by), open(sys.argv[1] + '/map.pickle', 'wb'))
