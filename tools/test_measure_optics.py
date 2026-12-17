import tempfile
from pathlib import Path
import unittest

from PIL import Image

from measure_optics import measure, metrics


class TestOptics(unittest.TestCase):
    def test_sweep(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, value in [("front0", 255), ("front1", 255), ("side0", 255), ("side1", 0)]:
                im = Image.new("RGB", (4, 1))
                im.putpixel((0, 0), (value,) * 3)
                im.save(root / (name + ".png"))
            table = root / "shots.csv"
            table.write_text("run,lamp,angle,region,x,y,width,height,frames\n"
                             "A,left,10,halo,0,0,4,1,side*.png\n"
                             "A,left,0,halo,0,0,4,1,front*.png\n"
                             "B,left,5,halo,0,0,4,1,side*.png\n")
            side, front, unmatched = measure(table, 0.25)
            self.assertEqual(side["head_on_ratio"], 0.5)
            self.assertEqual(side["bright_pixels"], 0.5)
            self.assertAlmostEqual(side["edge_delta"], 0.5)
            self.assertEqual(side["flat_delta"], 0)
            self.assertAlmostEqual(side["parity_delta"], 0.25)
            self.assertEqual(front["sigma"], 0)
            self.assertIsNone(unmatched["head_on_ratio"])
            with self.assertRaises(ValueError):
                metrics([root / "side0.png"], (0, 0, 5, 1), 0.25)

    def test_no_samples(self):
        with self.assertRaises(ValueError):
            metrics([], (0, 0, 4, 1), 0.25)


if __name__ == "__main__":
    unittest.main()
