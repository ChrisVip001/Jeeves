def load(path):
    items = []
    with open(path) as f:
        for number, line in enumerate(f, start=1):
            line = line.rstrip("\n")
            if not line:
                continue
            done = line.startswith("x ")
            title = line[2:] if done else line
            items.append({"id": number, "title": title, "done": done})
    return items
