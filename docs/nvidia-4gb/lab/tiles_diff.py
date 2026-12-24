import pickle, sys, collections
words, again, second, by = pickle.load(open(sys.argv[1] + '/map.pickle', 'rb'))
COLS, ROWS = 40, 23
def cls(w):
    if not w & 1: return '.'
    b = lambda i: (w >> i) & 1
    A = (not b(9)) and b(4)
    if not b(1): k = (15 if b(10) else 12 if A else 10) if b(11) else (6 if b(10) else 3 if A else 1)
    else: k = ((14 if b(10) else 11) if A else (13 if b(10) else 9)) if b(11) else ((5 if b(10) else 2) if A else (4 if b(10) else 0))
    return chr(65 + k)
print('left: class from the word in the buffer now ("." = word 0) | right: class of the list the tile is in ("." = none)')
for y in range(ROWS):
    l = ''.join(cls(words[y*COLS+x] or 0) for x in range(COLS)); r = ''.join(chr(65 + by[(y, x)][0]) if (y, x) in by else '.' for x in range(COLS))
    print('%2d %s | %s' % (y, l, r))
print('word xor list word:', collections.Counter('%04x' % ((words[y*COLS+x] & 0xffff) ^ w) for (y, x), (k, w) in by.items()).most_common(12))
print('second words:', collections.Counter('%x' % (w or 0) for w in second[:920]).most_common(8), ' rows 23:', collections.Counter('%x' % (w or 0) for w in words[920:960]).most_common(4))
