(function (data, compId, begin, interval, stop, product) {
    product = product || "M3WE";
    function t(ja,en) { return app.isoLanguage.indexOf("ja") === 0 ? ja : en; }
    var comp = app.project.itemByID(compId);
    if (!(comp instanceof CompItem)) throw new Error(t("リンク先のコンポジションがありません。","Linked composition not found."));
    var times = [], cuts = {}, i, spec, node, made = [];
    for (i = 0; i < data.frames; ++i) times.push(begin + i * interval);
    if (data.camera) {
        for (i = 0; i < data.camera.cuts.length; ++i) cuts[data.camera.cuts[i]] = true;
    }
    for (i = 0; i < data.changes.length; ++i) cuts[data.changes[i]] = true;
    function record(layer) {
        made.push(layer);
        layer.inPoint = begin;
        layer.outPoint = stop;
        return layer;
    }
    function set(layer, groupName, propertyName, values) {
        var prop = layer.property(groupName).property(propertyName);
        if (values.length === 1) {
            prop.setValue(values[0]);
            return;
        }
        prop.setValuesAtTimes(times, values);
        for (var k = 1; k <= prop.numKeys; k++) {
            if (cuts[k]) prop.setInterpolationTypeAtKey(k, KeyframeInterpolationType.LINEAR, KeyframeInterpolationType.HOLD);
            else prop.setInterpolationTypeAtKey(k, KeyframeInterpolationType.LINEAR);
        }
    }
    var center = [data.width / 2, data.height / 2];
    var transform = "ADBE Transform Group", lighting = "ADBE Light Options Group";
    app.beginUndoGroup(t(product + " からレイヤーを作成","Create Layers from " + product));
    try {
        if (data.camera) {
            spec = data.camera;
            node = record(comp.layers.addCamera(product + (data.parallel ? t(" カメラ（平行投影の近似）"," Camera (Approx. Orthographic)") : t(" カメラ"," Camera")), center));
            node.autoOrient = AutoOrientType.CAMERA_OR_POINT_OF_INTEREST;
            set(node, transform, "ADBE Position", spec.positions);
            set(node, transform, "ADBE Anchor Point", spec.targets);
            set(node, transform, "ADBE Rotate Z", spec.roll);
            set(node, "ADBE Camera Options Group", "ADBE Camera Zoom", spec.zoom);
        }
        for (i = data.lights.length - 1; i >= 0; i--) {
            spec = data.lights[i];
            node = record(comp.layers.addLight(product + " " + spec.name, center));
            node.lightType = spec.kind === "Directional" ? LightType.PARALLEL :
                (spec.kind === "Point" ? LightType.POINT : LightType.AMBIENT);
            if (spec.positions.length) set(node, transform, "ADBE Position", spec.positions);
            if (spec.targets.length) {
                node.autoOrient = AutoOrientType.CAMERA_OR_POINT_OF_INTEREST;
                set(node, transform, "ADBE Anchor Point", spec.targets);
            }
            set(node, lighting, "ADBE Light Color", spec.colors);
            set(node, lighting, "ADBE Light Intensity", spec.intensity);
            node.enabled = spec.enabled;
        }
        for (i = data.tracks.length - 1; i >= 0; i--) {
            spec = data.tracks[i];
            node = record(comp.layers.addNull(comp.duration));
            node.name = product + " " + spec.name;
            node.threeDLayer = true;
            set(node, transform, "ADBE Position", spec.points);
        }
        if (!made.length) throw new Error(t("取り出せるデータがありません。シーンやモデルを確認してください。","No data to extract. Check the scene and model."));
        return made.length;
    } catch (failure) {
        for (i = made.length - 1; i >= 0; --i) made[i].remove();
        throw failure;
    } finally { app.endUndoGroup(); }
})
