"""Regression coverage for component input selection in demo deployments."""

import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from demo_inputs import fingerprints


class DemoInputTests(unittest.TestCase):
    """Each kind of change invalidates precisely its build component."""

    def test_components(self):
        for path, expected in (
            (b"tools/demo/src/app.ts", "worker"),
            (b"tools/demo/README.md", "worker"),
            (b"crates/bookclerkd/src/main.rs", "runtime"),
            (b"packaging/demo/bake-seed.sh", "seed"),
        ):
            with self.subTest(path=path):
                old = fingerprints(b"100644 blob old\t" + path + b"\0")
                new = fingerprints(b"100644 blob new\t" + path + b"\0")
                self.assertEqual([key for key in old if old[key] != new[key]], [expected])

    def test_named_container_image(self):
        """Run the deployment rewrite for published and locally built images."""
        root = Path(__file__).resolve().parents[2]
        workflow = yaml.safe_load((root / ".github/workflows/demo-deploy.yml").read_text())
        steps = workflow["jobs"]["deploy"]["steps"]
        rewrite = next(step["run"] for step in steps if step.get("name") == "Point wrangler at the demo image")
        for image in ("bookclerk-demo:local", "ghcr.io/example/demo@sha256:" + "a" * 64):
            with self.subTest(image=image), tempfile.TemporaryDirectory() as directory:
                config = Path(directory) / "wrangler.toml"
                shutil.copyfile(root / "tools/demo/wrangler.toml", config)
                subprocess.run(
                    ["bash", "-c", rewrite], cwd=directory, check=True,
                    env={**os.environ, "RUNNER_TEMP": directory, "IMAGE": image},
                )
                worker = tomllib.loads(config.read_text())
                (container,) = worker["containers"]
                self.assertEqual(container["scheduling_policy"], "durable_object")
                bindings = {b["name"]: b["class_name"] for b in worker["durable_objects"]["bindings"]}
                self.assertEqual(bindings["SESSIONS"], container["class_name"])
                self.assertNotEqual(bindings["SESSIONS"], bindings["LEGACY_SESSIONS"])
                dockerfile = Path(container["images"]["base"]["dockerfile"])
                self.assertEqual(dockerfile.read_text(), f"FROM {image}\n")

    def test_manual_seed_refresh_after_worker_only_deploy(self):
        """Run the deploy gate with a live Worker whose only image is its parent."""
        root = Path(__file__).resolve().parents[2]
        workflow = yaml.safe_load((root / ".github/workflows/demo-deploy.yml").read_text())
        gate = next(step["run"] for step in workflow["jobs"]["deploy"]["steps"] if step.get("id") == "gate")
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)

            def git(*args):
                return subprocess.check_output(
                    ["git", "-c", "user.name=Test", "-c", "user.email=test@example.org", *args],
                    cwd=repo, text=True,
                ).strip()

            git("init", "--quiet")
            (repo / "scripts").mkdir()
            for name in ("demo_inputs.py", "demo_image.py"):
                shutil.copyfile(root / "scripts" / name, repo / "scripts" / name)
            worker_dir = repo / "tools/demo"
            worker_dir.mkdir(parents=True)
            worker = worker_dir / "app.ts"
            worker.write_text("first")
            git("add", ".")
            git("commit", "-qm", "Published image")
            ancestor = git("rev-parse", "HEAD")
            worker.write_text("second")
            git("commit", "-qam", "Worker-only deploy")
            live = git("rev-parse", "HEAD")
            # Only the ancestor has a registry manifest. Validate the signer,
            # source and digest that the gate supplies for that candidate.
            services = r'''
curl() { printf '{"configured":true,"version":"%s"}' "$LIVE_SHA"; }
docker() {
  if [[ "$*" == *":sha-${ANCESTOR:0:12} "* ]]; then
    printf '{"digest":"%s"}' "$DIGEST"
  else
    echo "manifest unknown" >&2
    return 1
  fi
}
gh() {
  case "$*" in
    *"contents/packaging/demo/bake-seed.sh?ref=$LIVE_SHA"*) return 0 ;;
    *"/workflows/images-publish.yml/runs?"*) echo "$ANCESTOR" ;;
    *"compare/$ANCESTOR...$LIVE_SHA "*) echo ahead ;;
    "attestation verify oci://ghcr.io/bookclerk/bookclerk-demo@$DIGEST --repo Bookclerk/bookclerk --signer-workflow Bookclerk/bookclerk/.github/workflows/images-publish.yml --source-digest $ANCESTOR --deny-self-hosted-runners") "$VERIFIED" ;;
    *) return 1 ;;
  esac
}
'''
            output = repo / "outputs"
            digest = "sha256:" + "a" * 64
            for verified in ("true", "false"):
                with self.subTest(verified=verified):
                    output.write_text("")
                    env = {
                        **os.environ, "READY": "true", "EVENT": "workflow_dispatch",
                        "REFRESH": "true", "DOMAIN": "example.org", "DEMO_URL": "",
                        "SHA": live, "LIVE_SHA": live, "ANCESTOR": ancestor, "DIGEST": digest,
                        "VERIFIED": verified, "OWNER": "Bookclerk", "GITHUB_REPOSITORY": "Bookclerk/bookclerk",
                        "RUNNER_TEMP": directory, "GITHUB_OUTPUT": str(output),
                    }
                    run = subprocess.run(["bash", "-c", services + gate], cwd=repo, env=env, capture_output=True, text=True)
                    if verified == "false":
                        # A refresh asked for by hand that can't run fails
                        # rather than pass green having baked nothing.
                        self.assertEqual(run.returncode, 1, run.stdout + run.stderr)
                        self.assertIn("::error::No compatible published runtime", run.stdout)
                        self.assertEqual(output.read_text(), "")
                        continue
                    self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
                    values = dict(line.split("=", 1) for line in output.read_text().splitlines())
                    self.assertEqual(values, {
                        "deploy": "true", "sha": live, "refresh": "true",
                        "image": f"ghcr.io/bookclerk/bookclerk-demo@{digest}",
                    })


if __name__ == "__main__":
    unittest.main()
