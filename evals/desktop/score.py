"""Read the official export for a completed public ladder. Never called in play."""
import math


def validate(game, data):
    rows = data["rounds"]
    if data["mode"] != "ladder":
        raise ValueError("Wrong mode")
    if game == "cups":
        if not (data["game"] == "A1-cups" and data["player"]["type"] == "agent"
                and data["seedBase"] == "A1-official-v1" and data["env"]["viewport"] == [1280, 800]
                and [r["level"] for r in rows] == [1, 1, 2, 2, 3, 3, 4, 4, 5, 5]
                and data["endedAt"] and data["summary"]["rounds"] == 10):
            raise ValueError("Invalid Cups ladder")
        points = [r["points"] for r in rows]
        score = data["score"]
        if data["summary"]["score"] != score or abs(sum(points) - score) > 1:
            raise ValueError("Unexpected Cups total")
        flags = data["summary"]["flags"]
        if any("blur" in str(x).lower() or "hidden" in str(x).lower() for x in flags):
            raise ValueError("Cups lost focus")
    else:
        if not (data["id"] == game and data["lang"] == "en" and data["role"] == "agent"
                and data["complete"] and data["initialLevel"] == 1 and data["valid"] == 5
                and [r["level"] for r in rows] == [1, 2, 3, 4, 5]
                and all(not r["voided"] and r["seed"] == data["seed"] for r in rows)):
            raise ValueError("Incomplete or invalid public ladder")
        points = [r["score"] for r in rows]
        score = data["average"]
        if abs(sum(points) / len(points) - score) > 1:
            raise ValueError("Unexpected average")
        flags = []
    if not all(math.isfinite(x) and 0 <= x <= 1000 for x in [score, *points]):
        raise ValueError("Out-of-range score")
    return dict(score=score, rounds=points, flags=flags,
                seeds=[r["seed"] for r in rows], version=data["version"])
