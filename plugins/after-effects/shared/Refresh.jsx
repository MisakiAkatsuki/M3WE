(function (itemId, product) {
    if (!app.project || app.isRenderEngine || app.project.renderQueue.rendering) return "busy";
    var source = app.project.itemByID(itemId);
    if (!source || !(source instanceof FootageItem)) return "missing";
    if (source.mainSource instanceof FileSource) {
        source.mainSource.reload();
        return "updated";
    }
    var tag = product === "MMD" ? "SM MMD Importer" : "SM M3WE";
    if (source.comment.indexOf((product || "M3WE") + ": ") !== 0) return "missing";
    var comps = source.usedIn, i, k, j, layer, effects, group, tick;
    for (i = 0; i < comps.length; ++i) {
        for (k = 1; k <= comps[i].numLayers; ++k) {
            layer = comps[i].layer(k);
            if (!(layer instanceof AVLayer) || !layer.source || layer.source.id !== itemId) continue;
            effects = layer.property("ADBE Effect Parade");
            for (j = 1; j <= effects.numProperties; ++j) {
                group = effects.property(j);
                if (group.matchName !== tag) continue;
                tick = group.property(tag + "-0028");
                // Adjacent integers must remain distinguishable even through
                // a single-precision host control. Accept larger saved values.
                if (tick) tick.setValue((tick.value + 1) % 16777216);
            }
        }
    }
    return "updated";
})
