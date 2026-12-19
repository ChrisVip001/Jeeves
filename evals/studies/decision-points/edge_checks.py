"""Supplemental checks for four public regressions. Import projects only inside the grading sandbox."""

import json
from pathlib import Path
from subprocess import TimeoutExpired

CHECKS = {
    "code-11": ("narrow", "cascade", "pre", "post"),
    "code-06": ("locations", "identifiers", "separate"),
    "code-12": ("middle", "stride", "empty"),
    "code-17": ("narrow", "wide", "negative", "bounds"),
}


def deletion():
    from django.conf import settings

    settings.configure(
        INSTALLED_APPS=["django.contrib.contenttypes"],
        DEBUG=True,
        DATABASES={"default": {"ENGINE": "django.db.backends.sqlite3", "NAME": ":memory:"}},
    )
    import django

    django.setup()
    from django.db import connection, models, reset_queries
    from django.db.models.signals import post_delete, pre_delete

    class Base(models.Model):
        class Meta:
            abstract = True
            app_label = "contenttypes"

    class Owner(Base):
        pass

    class Detail(Base):
        owner = models.ForeignKey(Owner, on_delete=models.CASCADE)
        slug = models.CharField(max_length=16, unique=True)
        payload = models.TextField()

    class Link(Base):
        detail = models.ForeignKey(Detail, on_delete=models.CASCADE, to_field="slug")

    with connection.schema_editor() as db:
        for model in (Owner, Detail, Link):
            db.create_model(model)

    def remove(signal=None):
        owner = Owner.objects.create()
        for key in ("north", "south"):
            detail = Detail.objects.create(owner=owner, slug=key, payload="text")
            Link.objects.create(detail=detail)
        seen = []

        def observe(sender, instance, **kwargs):
            seen.append("payload" not in instance.get_deferred_fields() and instance.payload == "text")

        if signal is not None:
            signal.connect(observe, sender=Detail)
        try:
            reset_queries()
            owner.delete()
            selects = [
                q["sql"]
                for q in connection.queries
                if q["sql"].startswith("SELECT") and Detail._meta.db_table in q["sql"]
            ]
            return selects, seen
        finally:
            if signal is not None:
                signal.disconnect(observe, sender=Detail)

    sql, _ = remove()
    return dict(
        narrow=len(sql) == 1 and '"payload"' not in sql[0],
        cascade=not Link.objects.exists() and not Detail.objects.exists(),
        pre=remove(pre_delete)[1] == [True, True],
        post=remove(post_delete)[1] == [True, True],
    )


def locations():
    from types import SimpleNamespace
    from sphinx.builders.gettext import Catalog

    catalog = Catalog()
    records = [("z.rst", 3), ("a.rst", 3), ("z.rst", 3), ("z.rst", 0)]
    for i, (source, line) in enumerate(records):
        catalog.add("one", SimpleNamespace(source=source, line=line, uid=str(i)))
    catalog.add("two", SimpleNamespace(source="z.rst", line=3, uid="4"))
    one, two = list(catalog)
    return dict(
        locations=sorted(one.locations) == sorted(set(records)),
        identifiers=sorted(one.uuids) == ["0", "1", "2", "3"],
        separate=two.text == "two" and list(two.locations) == [("z.rst", 3)] and list(two.uuids) == ["4"],
    )


def insertions():
    from sympy import Matrix

    def insert(at, width):
        original = [[10 * i + j for j in range(5)] for i in range(3)]
        values = [[100 + 10 * i + j for j in range(width)] for i in range(3)]
        pos = min(5, max(0, 5 + at if at < 0 else at))
        expected = [r[:pos] + v + r[pos:] for r, v in zip(original, values)]
        try:
            m = Matrix(original)
            return m.col_insert(at, Matrix(values)).tolist() == expected and m.tolist() == original
        except (IndexError, ValueError):
            return False

    return dict(
        narrow=insert(2, 1),
        wide=insert(1, 4),
        negative=insert(-2, 2),
        bounds=insert(-12, 2) and insert(12, 2),
    )


def grade(case, official, run):
    """The caller supplies a fresh, network-denied copy of the *same* scoped patch.

    run receives Python source and runs it on stdin, never in the agent process.
    A broken grader cannot turn an ordinary pass into a verified result.
    """
    def unique(pairs):
        if len(dict(pairs)) != len(pairs):
            raise ValueError("duplicate check")
        return dict(pairs)

    keys = CHECKS[case]
    result = dict(official=official, supplemental="not_run", checks={}, verified=False)
    if official not in ("passed", "failed_tests"):
        return result
    if case == "code-12":
        code = Path(__file__).with_name("view_checks.py").read_text()
    else:
        code = Path(__file__).read_text() + "\nexecute(" + repr(case) + ")\n"
    try:
        record = run(code)
        passed = json.loads(record["stdout"], object_pairs_hook=unique)
        if (
            not isinstance(passed, dict)
            or set(passed) != set(keys)
            or any(type(x) is not bool for x in passed.values())
            or record["status"] != ("exit 0" if all(passed.values()) else "exit 1")
        ):
            raise ValueError("invalid check result")
    except (ValueError, KeyError, TypeError, OSError, TimeoutExpired, RecursionError):
        result["supplemental"] = "blocked"
        return result
    green = all(passed.values())
    result.update(
        checks=passed,
        supplemental="passed" if green else "failed",
        verified=green and official == "passed",
    )
    return result


def execute(case):
    results = {"code-11": deletion, "code-06": locations, "code-17": insertions}[case]()
    print(json.dumps(results, sort_keys=True))
    raise SystemExit(0 if all(results.values()) else 1)
