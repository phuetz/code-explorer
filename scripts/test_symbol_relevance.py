"""Vérifier les identités et dénominateurs du banc, sans invoquer la CLI."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("bench", Path(__file__).with_name("symbol-relevance-bench.py"))
bench = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bench)


class RelevanceMetricsTest(unittest.TestCase):
    def test_compact_identity_preserves_type_and_ignores_line_range(self):
        output = "Results 1-1:\nphysics.js:22-23 [Property  ] driftGrip | driftGrip: 4.2\n"
        self.assertEqual(bench.identities(output), [("physics.js", "Property", "driftGrip")])
        self.assertEqual(bench.identities("src\\main.cs:3 [Class ] HTTPServer | class HTTPServer"),
                         [("src/main.cs", "Class", "HTTPServer")])

    def test_hit_is_not_recall_and_negatives_have_separate_denominator(self):
        one = ["a.js", "Function", "point"]
        two = ["a.js", "Property", "point"]
        positive = bench.evaluate({"query": "point", "expected": [one, two]}, [tuple(one)], 5)
        negative = bench.evaluate({"query": "missing", "expected": []}, [], 5)
        result = bench.metrics([positive, negative], 5)
        self.assertEqual(result["hit@5"], 1)
        self.assertEqual(result["macro_recall@5"], 0.5)
        self.assertEqual(result["micro_recall@5"], 0.5)
        self.assertEqual(result["negative_passed"], 1)
        self.assertEqual(result["cases_passed"], 1)

    def test_rank_forbidden_and_type_mismatch_can_fail_despite_a_hit(self):
        function = ("a.js", "Function", "point")
        prop = ("a.js", "Property", "point")
        case = {"query": "point", "expected": [function], "first": function, "forbidden": [prop]}
        row = bench.evaluate(case, [prop, function], 5)
        self.assertFalse(row["passed"])
        self.assertEqual(row["reciprocal_rank"], 0.5)
        self.assertFalse(row["first_ok"])
        self.assertTrue(row["forbidden_found"])
        self.assertEqual(bench.evaluate(case, [prop], 5)["recall"], 0)


if __name__ == "__main__":
    unittest.main()
