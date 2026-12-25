# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Pure configuration and ownership tests; real Docker tests run in CI."""
import importlib.machinery
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
loader = importlib.machinery.SourceFileLoader("kagi_demo", str(ROOT / "scripts/kagi-demo"))
spec = importlib.util.spec_from_loader(loader.name, loader)
demo = importlib.util.module_from_spec(spec)
loader.exec_module(demo)


class DemoTest(unittest.TestCase):
    def plan(self):
        return {"salt": 417, "protection": {"type": "reed_solomon", "k": 2, "m": 4},
                "chunk_replicas": 1,
                "disks": [{"host": f"custom.host.{i}", "id": f"d{i}-{j}",
                           "site": f"site{i}", "rack": f"rack{i}", "networks": [f"net{i}"]}
                          for i in range(6) for j in range(6)]}

    def test_default_topology(self):
        c = demo.make_config("node1", "demo", "key", "hash", "meta")
        hosts = c["cluster"]["hosts"]
        self.assertEqual(len(hosts), 6)
        self.assertTrue(all(len(h["disks"]) == 6 for h in hosts))
        self.assertTrue(all(d["storage_kind"] == "directory" and d["capacity_bytes"] == 4194304
                            for h in hosts for d in h["disks"]))
        self.assertEqual(len(c["metadata"]["peers"]), 5)
        self.assertEqual(len(c["post_quantum"]["peer_public_keys"]), 5)
        self.assertTrue(c["post_quantum"]["required"])

    def test_full_default_and_portable_opt_out(self):
        for profile in ("full", "portable"):
            with tempfile.TemporaryDirectory() as temporary:
                state = Path(temporary) / "demo"
                example = demo.Demo(state, 10) if profile == "full" else demo.Demo(state, 10, build_profile=profile)
                with patch.object(demo, "command", side_effect=RuntimeError("stop after build invocation")) as cmd:
                    with self.assertRaisesRegex(RuntimeError, "stop after build invocation"):
                        example.up()
                    self.assertIn(f"KAGI_BUILD_PROFILE={profile}", cmd.call_args.args)

    def test_plan_keeps_ids_domains_and_geometry(self):
        plan = self.plan()
        hosts = demo.planned_hosts(plan)
        c = demo.make_config("node1", "demo", "new-key", "new-hash", "meta", hosts, plan)
        self.assertEqual(c["cluster"]["placement_plan"], plan)
        self.assertEqual(c["cluster"]["placement_salt"], 417)
        self.assertEqual(c["local_host"], "custom.host.0")
        self.assertEqual(c["cluster"]["hosts"][0]["endpoint"], "https://node1:7400")
        self.assertEqual(c["cluster"]["erasure"], {"backend": "cpu"})
        self.assertNotIn("chunk_replicas", c["cluster"])
        self.assertEqual(c["post_quantum"]["peer_public_keys"]["custom.host.1"], "/demo/pki/node2.pub")
        self.assertEqual(c["join_key_b64"], "new-key")

    def test_unsafe_disk_id_rejected(self):
        plan = self.plan()
        plan["disks"][0]["id"] = "../outside"
        with self.assertRaises(RuntimeError):
            demo.planned_hosts(plan)

    def test_no_adoption_or_removal_of_unowned_directory(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary)
            (state / "keep").write_text("untouched")
            with patch.object(demo, "command") as cmd:
                with self.assertRaises(RuntimeError):
                    demo.Demo(state, 10).down()
                cmd.assert_not_called()
            self.assertEqual((state / "keep").read_text(), "untouched")

    def test_compose_loopback_and_unprivileged(self):
        state = Path("/tmp/kagi-demo-test")
        config = demo.compose_config(state, "kagi-demo-0123456789abcdef")
        for node, service in config["services"].items():
            self.assertEqual(service["ports"][0]["host_ip"], "127.0.0.1")
            self.assertEqual(service["volumes"][0]["source"], str(state / node))
            self.assertEqual(service["cap_drop"], ["ALL"])
            self.assertNotIn("privileged", service)
            self.assertEqual(service["pull_policy"], "never")

    def test_cleanup_only_unique_project(self):
        with tempfile.TemporaryDirectory() as temporary:
            state = Path(temporary) / "demo"
            state.mkdir()
            project = "kagi-demo-0123456789abcdef"
            demo.write_json(state / demo.MARKER, {"version": 1, "project": project})
            with patch.object(demo, "output", side_effect=["", "image-id"]) as output:
                with patch.object(demo, "command") as cmd:
                    demo.Demo(state, 10).down()
                    self.assertIn(project, cmd.call_args_list[0].args)
                    self.assertIn("down", cmd.call_args_list[0].args)
                    self.assertEqual(cmd.call_args_list[1].args, ("docker", "image", "rm", project))
                    self.assertIn(f"label={demo.LABEL}={project}", output.call_args_list[0].args)
            self.assertFalse(state.exists())


if __name__ == "__main__":
    unittest.main()
