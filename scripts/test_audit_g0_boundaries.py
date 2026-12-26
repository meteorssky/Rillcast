import unittest
from audit_g0_boundaries import summarize
from new_g0_boundary_fixture import playlist


class BoundaryAuditTests(unittest.TestCase):
    def test_synthetic_boundaries_are_not_twitch_ads(self):
        result = summarize(playlist())
        self.assertEqual(result["discontinuity_tags"], 51)
        self.assertEqual(result["unique_daterange_ids"], 51)
        self.assertEqual(result["twitch_ad_marker_candidates"], 0)

    def test_quoted_commas_repeated_ids_and_candidates(self):
        data = ('#EXTM3U\n#EXT-X-DATERANGE:ID="a,private",X-INFO="x,y"\n'
                '#EXT-X-DATERANGE:ID="a,private",CLASS="twitch-stitched-ad"\n'
                '#EXT-X-DATERANGE:ID="stitched-ad-2",CLASS="other"\n'
                '#EXT-X-DATERANGE:ID="a,private",CLASS="twitch-stitched-ad"\n'
                '#EXT-X-DISCONTINUITY\nhttps://example.invalid/?token=secret\n')
        result = summarize(data)
        self.assertEqual(result["daterange_tags"], 4)
        self.assertEqual(result["unique_daterange_ids"], 2)
        self.assertEqual(result["twitch_ad_marker_candidates"], 2)
        self.assertNotIn("private", str(result))
        self.assertNotIn("secret", str(result))

    def test_rejects_malformed_or_conflicting_dateranges(self):
        for line in ('ID="bad', 'ID=unquoted', 'ID="a",ID="b"',
                     'ID="a",CLASS="x",', 'ID="a"x'):
            with self.subTest(line=line), self.assertRaises(ValueError):
                summarize('#EXTM3U\n#EXT-X-DATERANGE:' + line)
        with self.assertRaises(ValueError):
            summarize('#EXTM3U\n#EXT-X-DATERANGE:ID="a",CLASS="x"\n#EXT-X-DATERANGE:ID="a",CLASS="y"')


if __name__ == "__main__":
    unittest.main()
