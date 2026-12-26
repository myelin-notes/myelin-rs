// Isolate the geometry-heavy case from property-only handwriting edits.
impl Canvas {
    fn churn(&mut self, n: usize, p: usize, f: usize, history: bool, out: &mut Metrics) {
        mem(out, "loaded");
        out.insert("bytes", self.save().len() as f64);
        let mut undo = history.then(|| self.history());
        let count = n * f / 100;
        let sv = self.doc.transact().state_vector();
        let start = Instant::now();
        {
            let mut t = self.doc.transact_mut();
            for i in n - count..n {
                let u = id(i);
                let k = key(u);
                let value = record(u, &points(i, p, 2.), false);
                let value = if self.inline {
                    Self::ranked(&value, self.rows[&u].birth)
                } else {
                    value
                };
                if self.model == B {
                    let Some(Out::YMap(m)) = self.maps[GEO].get(&t, &k) else {
                        panic!()
                    };
                    m.insert(&mut t, FIELDS[GEO], value);
                } else {
                    self.maps[GEO].insert(&mut t, k, value);
                }
            }
        }
        self.refresh();
        out.insert("replace_ms", ms(start));
        mem(out, "history");
        out.insert("replace_bytes", self.encode(&sv).len() as f64);
        out.insert("replaced_snapshot", self.save().len() as f64);
        if let Some(h) = &mut undo {
            let start = Instant::now();
            assert!(h.undo_blocking());
            self.refresh();
            out.insert("undo_ms", ms(start));
            assert_eq!(
                self.words(&self.doc.transact(), id(n - 1)),
                points(n - 1, p, 0.)
            );
            let start = Instant::now();
            assert!(h.redo_blocking());
            self.refresh();
            out.insert("redo_ms", ms(start));
            h.clear_all();
        }
        assert_eq!(
            self.words(&self.doc.transact(), id(n - 1)),
            points(n - 1, p, 2.)
        );
        mem(out, "cleared");
        out.insert("cleared_bytes", self.save().len() as f64);
        let opened = Self::load(self.model, &self.save());
        out.insert("reopened_bytes", opened.save().len() as f64);
        assert_eq!(
            opened.words(&opened.doc.transact(), id(n - 1)),
            points(n - 1, p, 2.)
        );
    }
}
