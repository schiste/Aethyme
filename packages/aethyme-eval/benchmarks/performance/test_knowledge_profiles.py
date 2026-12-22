import unittest

from knowledge_profiles import POPULATIONS, PROFILES, simulate


class Profiles(unittest.TestCase):
    def test_population_and_replay(self):
        for profile in PROFILES:
            for n in POPULATIONS:
                row = simulate(n, profile, "cold")
                self.assertEqual(row, simulate(n, profile, "cold"))
                self.assertEqual(row["active"] + row["offline"], n)
                self.assertLessEqual(row["executing_peak"], 2)
                self.assertLessEqual(row["completed"], row["active"])
                self.assertGreaterEqual(row["coverage"], 0)

    def test_failures_and_cache(self):
        for profile in ("low_space", "no_capacity"):
            self.assertIsNone(simulate(100, profile, "warm")["throughput_per_s"])
        self.assertEqual(simulate(10, "crash", "warm")["recovery_ms"], 50)
        self.assertEqual(simulate(10, "interrupted", "warm")["coverage"], .5)
        self.assertGreater(simulate(10, "rebase", "warm")["write_amplification"], 1)
        self.assertGreater(simulate(1000, "slow_disk", "cold")["starved"], 0)
        self.assertGreater(simulate(10, "hot", "cold")["latency_ms"]["p99"],
                           simulate(10, "hot", "warm")["latency_ms"]["p99"])
        with self.assertRaises(ValueError):
            simulate(1001, "hot", "cold")
