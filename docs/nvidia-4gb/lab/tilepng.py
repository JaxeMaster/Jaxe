import sys, pickle, collections
from PIL import Image
import numpy as np
d = sys.argv[1]
words, again, second, by = pickle.load(open(d + '/map.pickle', 'rb'))
for f in sys.argv[2:]:
    im = Image.open(d + '/' + f); a = np.array(im)
    print('==', f, im.mode, a.shape, a.dtype, 'min', a.min(), 'max', a.max())
    b = a if a.ndim == 2 else a[..., 0]
    vals = collections.Counter(b.flatten().tolist())
    print('  values', vals.most_common(12))
    if len(vals) <= 12:
        key = {v: '0123456789ABCDEFGH'[i] for i, v in enumerate(sorted(vals))}
        print('  key', {v: k for k, v in key.items()})
        for y in range(min(23, b.shape[0])):
            r = ''.join(chr(65 + by[(y, x)][0]) if (y, x) in by else '.' for x in range(40))
            print('  %2d %s | %s' % (y, ''.join(key[v] for v in b[y, :40].tolist()), r))
