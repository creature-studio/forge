from pathlib import Path
import tempfile
import unittest

import forge_terminal_state_candidate as candidate
from train_forge_terminal_state_candidate import fixture_examples, snapshot

class CursorCandidateTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.model=candidate.Model()
        for _ in range(3):
            for x,y in fixture_examples():
                cls.model.update(x,y)

    def test_idle_only_when_caret_is_at_current_composer(self):
        rows=["earlier response", ">", "keyboard shortcuts"]+[""]*24
        self.assertEqual(candidate.render(self.model,snapshot(rows,1,2))["state"],"idle")
        self.assertNotEqual(candidate.render(self.model,snapshot(rows,2,2))["state"],"idle")
        self.assertNotEqual(candidate.render(self.model,{"lines":rows})["state"],"idle")
        self.assertNotEqual(candidate.render(self.model,snapshot(rows,1,2,True))["state"],"idle")

    def test_identical_frame_is_not_idle_after_a_queued_submit(self):
        same_frame=snapshot([">","keyboard shortcuts"]+[""]*16,0,2)
        self.assertEqual(candidate.render(self.model,same_frame)["state"],"idle")
        during=candidate.render(self.model,same_frame,submission_pending=True)
        self.assertEqual(during["state"],"unknown")
        self.assertEqual(during["reason"],"submitted_waiting_for_evidence")
        blocked=snapshot(["Run this command?","› 1. Yes, run","2. No, cancel","Enter confirm"],1,0,True)
        self.assertEqual(candidate.render(self.model,blocked,submission_pending=True)["state"],"blocked")

    def test_draft_never_exposed_as_idle(self):
        for rows, row in [(["› pending input", "keyboard shortcuts"],0),
                          (["› this is the first line", "continued draft"],1)]:
            self.assertNotEqual(candidate.render(self.model,snapshot(rows,row,3))["state"],"idle")

    def test_opencode_geometry_maps_to_shared_features_only_at_live_caret(self):
        rows=["    ┃", '    ┃  Ask anything… "A new task"', "    ┃", "    ┃  Build · GLM", "    ╹▀▀▀▀▀▀▀"]
        live=snapshot(rows,1,7)
        live["terminal"]["alternate_screen"]=True
        self.assertNotEqual(candidate.render(self.model,live)["state"],"idle")
        self.assertEqual(candidate.render(self.model,live,profile="agent:opencode")["state"],"idle")
        away={**live,"terminal":{**live["terminal"],"cursor":[2,0]}}
        self.assertNotEqual(candidate.render(self.model,away,profile="agent:opencode")["state"],"idle")
        typed={**live,"terminal":{**live["terminal"],"cursor":[1,18]}}
        self.assertNotEqual(candidate.render(self.model,typed,profile="agent:opencode")["state"],"idle")
        loose=snapshot(rows[:2]+["plain shell console"],1,7)
        loose["terminal"]["alternate_screen"]=True
        self.assertNotEqual(candidate.render(self.model,loose,profile="agent:opencode")["state"],"idle")

    def test_codex_splash_is_not_an_activity_spinner(self):
        rows=["⣤⣤⣤⣤⣤⣤⣤⣤⣤⣤", "› Ask Codex to do anything", "context"]
        live=snapshot(rows,1,2)
        self.assertNotEqual(candidate.render(self.model,live)["state"],"idle")
        self.assertEqual(candidate.render(self.model,live,profile="agent:codex")["state"],"idle")
        rows[0]="⣟ Generating..."
        self.assertNotEqual(candidate.render(self.model,live,profile="agent:codex")["state"],"idle")

    def test_candidates_are_not_overwritten(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/"candidate.json"
            self.model.save(p)
            with self.assertRaises(FileExistsError): self.model.save(p)
            self.assertEqual(candidate.Model.load(p).weights,self.model.weights)

if __name__=="__main__":
    unittest.main()
