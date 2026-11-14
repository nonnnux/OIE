"""Counterexamples for evaluation accounting, independent of extractor rules."""
import copy
import unittest
from semantic_dataset import annotated
from semantic_evaluate import evaluate, prf, ratio, wilson_lower


class Accounting(unittest.TestCase):
    def test_unicode_annotations_use_bytes(self):
        text, mentions = annotated("🙂 [[베릴~company~beryl]]!")
        m = mentions[0]
        self.assertEqual(text.encode()[m["start"]:m["end"]].decode(), "베릴")
        self.assertEqual(m["start"], 5)

    def test_empty_output_is_not_perfect_precision(self):
        self.assertIsNone(prf(0,0,3)["precision"]["value"])
        self.assertEqual(prf(0,0,3)["recall"]["value"],0)
        self.assertIsNone(ratio(0,0)["value"])
        self.assertIsNone(wilson_lower(0,0))

    def test_wrong_links_count_both_false_positive_and_missed_gold(self):
        case = dict(id="counterexample", text="Alias", mentions=[dict(start=0,end=5,category="company",entity="correct")],
                    claims=[],comparison=None,critical=True)
        result = dict(mentions=[dict(local_id="m",span=dict(start=0,end=5),categories=["company"])],
                      candidates=[dict(mention_id="m",state="candidate",identifier=dict(value="wrong"))],claims=[])
        m = evaluate([case],[dict(id=case["id"],conservative=result)],"conservative")
        self.assertEqual((m["links"]["tp"],m["links"]["fp"],m["links"]["fn"]),(0,1,1))
        self.assertEqual(m["critical"]["wrong_proposals"],1)
        abstention = copy.deepcopy(result)
        abstention["candidates"] = []
        m = evaluate([case],[dict(id=case["id"],conservative=abstention)],"conservative")
        self.assertEqual(m["abstention"]["value"],1)
        self.assertIsNone(m["conditional_link_accuracy"]["value"])
        self.assertEqual(m["links"]["fn"],1)


if __name__ == "__main__":
    unittest.main()
