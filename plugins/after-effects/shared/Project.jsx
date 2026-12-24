(function (path, book, product, options) {
    var mmd = product === "MMD", tag = mmd ? "SM MMD Importer" : "SM M3WE";
    var file = new File(path), title = file.displayName.replace(/\.(m3we|pmm)$/i, "");
    var jp = app.isoLanguage.indexOf("ja") === 0, comp, folder, completed = false, created = [], sources = {};
    var items = app.project.items, i, entry = book.sequence, scenes = book.scenes;
    function t(ja, en) { return jp ? ja : en; }
    function find(id) {
        if (id === 0 && book.sequence) return book.sequence;
        for (var n = 0; n < scenes.length; n++) if (scenes[n].id === id) return scenes[n];
        throw new Error(t("指定されたシーンが見つかりません。", "Scene not found."));
    }
    function promptImport() {
        var win = new Window("dialog", t("M3WE プロジェクトの読み込み","Import M3WE Project"));
        win.orientation = "column"; win.alignChildren = ["fill", "top"]; win.margins = 16; win.spacing = 10;
        function row(caption, list) {
            var line = win.add("group");
            line.add("statictext", undefined, caption).preferredSize.width = jp ? 94 : 78;
            if (list.length === 1) {
                var value = line.add("statictext", undefined, list[0]);
                value.preferredSize.width = jp ? 286 : 302;
                value.helpTip = list[0];
                return null;
            }
            var field = line.add("dropdownlist", undefined, list);
            field.preferredSize.width = jp ? 286 : 302; field.selection = 0;
            return field;
        }
        var modes = [t("フッテージ","Footage")];
        if (book.sequence && book.cuts.length) modes.push(t("コンポジション","Composition"));
        var kind = row(t("読み込み形式","Import As"),modes);
        var labels = [], ids = [], k;
        if (book.sequence) {
            labels.push(t("シーケンス　","Sequence   ") + book.sequence.name); ids.push(0);
        }
        for (k = 0; k < scenes.length; ++k) {
            labels.push(t("シーン　","Scene   ") + scenes[k].name); ids.push(scenes[k].id);
        }
        var target = row(t("読み込み対象","Source"),labels);
        var summary = win.add("statictext",undefined,"");
        var hint = win.add("statictext",undefined,"",{multiline:true});
        hint.preferredSize = [390,36];
        var actions = win.add("group"); actions.alignment = "right";
        actions.add("button",undefined,t("読み込み","Import"),{name:"ok"});
        actions.add("button",undefined,t("キャンセル","Cancel"),{name:"cancel"});
        function expanded() { return !!kind && kind.selection.index === 1; }
        function currentId() { return ids[target ? target.selection.index : 0]; }
        function update() {
            var all = expanded();
            if (target) {
                if (all && target.selection.index !== 0) target.selection = 0;
                target.enabled = !all;
                target.helpTip = labels[target.selection.index];
            }
            var spec = find(currentId());
            summary.text = spec.width + " × " + spec.height + "    " + spec.fps + " fps    " +
                (spec.frames / spec.fps).toFixed(2) + t(" 秒"," s");
            hint.text = all ? t("カットごとにレイヤーを作成します。\n各シーンは元のプロジェクトにリンクします。",
                "Create a layer for each cut.\nEach scene stays linked to the M3WE project.") :
                t("映像を1つのレイヤーとして読み込みます。\n元のプロジェクトを保存すると映像が更新されます。",
                  "Import the video as a single layer.\nSaving the M3WE project updates the video.");
        }
        if (kind) { kind.selection = 1; kind.onChange = update; }
        else if (target) {
            for (k=0;k<ids.length;k++) if (ids[k]===book.defaultId) target.selection=k;
        }
        if (target) target.onChange = update;
        update(); win.center();
        if (win.show() !== 1) return null;
        return {expand:expanded(), scene:currentId(), show:true};
    }
    if (!file.exists) throw new Error(t("ファイルが見つかりません。","File not found."));
    if (!options) options = mmd ? {expand:false,scene:1,show:true} : promptImport();
    if (!options) return "cancel";
    var expand = !!(options.expand && entry && book.cuts.length);
    if (!expand) entry = find(options.scene === undefined ? book.defaultId : options.scene);
    var seconds = entry.frames / entry.fps;
    if (seconds > 10800 || entry.fps > 99) throw new Error(t("AEの長さまたはフレームレートの上限を超えています。","Duration or frame rate exceeds AE limits."));
    var revision = file.fsName + "|" + file.length + "|" + String(file.modified);
    function parameter(fx, id) {
        var p = fx.property(tag + "-" + ("0000" + id).slice(-4));
        if (!p) throw new Error(t("プラグインのバージョンが一致しません。","Plug-in version mismatch.") + " " + id);
        return p;
    }
    function link(layer, scene, cut, grade) {
        var effects = layer.property("ADBE Effect Parade");
        if (!effects.canAddProperty(tag)) throw new Error(product + t(" の描画プラグインがありません。"," render plug-in is missing."));
        var fx = effects.addProperty(tag);
        if (!mmd && scene) parameter(fx,8).setValue(scene);
        if (cut && cut.effects) parameter(fx,29).setValue(cut.id);
        if (cut && cut.offset) parameter(fx,31).setValue(cut.offset);
        if (grade) parameter(fx,30).setValue(grade);
        var hash = 1;
        for (var j = 0; j < revision.length; j++) hash = (hash * 31 + revision.charCodeAt(j)) % 16777216;
        parameter(fx,28).setValue(hash);
    }
    function solid(name, duration) {
        var layer = comp.layers.addSolid([0,0,0],name,entry.width,entry.height,1,duration);
        var art = layer.source;
        created.push(art);
        if (folder) art.parentFolder = folder;
        art.comment = product + ": " + file.fsName;
        if (art.comment !== product + ": " + file.fsName) throw new Error(t("リンク先のパスが長すぎます。","The source path is too long."));
        return layer;
    }
    function linear(p, times, values) {
        if (values.length === 1) { p.setValue(values[0]); return; }
        p.setValuesAtTimes(times,values);
        for (var j=1;j<=p.numKeys;j++) p.setInterpolationTypeAtKey(j,KeyframeInterpolationType.LINEAR);
    }
    function shot(scene, cut) {
        var n = scene.id, art = sources[n], layer;
        // Only the complete movie has the MediaCore stream's original timing and audio.
        if (!expand && !mmd && n === book.defaultId && (n === 0 || !book.sequence)) {
            try {
                var opt = new ImportOptions(file);
                if (opt.canImportAs(ImportAsType.FOOTAGE)) {
                    art = app.project.importFile(opt); created.push(art);
                }
            } catch (ignored) {}
        }
        if (art) layer=comp.layers.add(art,Math.max(seconds,scene.frames/scene.fps));
        else {
            layer=solid(n===0 ? title : scene.name,Math.max(seconds,scene.frames/scene.fps));
            sources[n]=layer.source;
        }
        link(layer,n,cut,0);
        layer.name = n===0 ? title : scene.name;
        // AE can reset a still's out point when its in point changes. Keep
        // the layer origin on the cut and address the scene in the effect.
        layer.startTime = cut ? cut.start/30 : 0;
        layer.inPoint = cut ? cut.start/30 : 0;
        layer.outPoint = cut ? Math.min(seconds,(cut.start+cut.length)/30) : seconds;
        if (cut) {
            layer.comment = "M3WE Cut " + cut.id;
            if (cut.blend>0) {
                // M3WE blends frames 1/(N+1) ... N/(N+1). The outgoing shot
                // remains opaque beneath the incoming one.
                linear(layer.property("ADBE Transform Group").property("ADBE Opacity"),
                    [cut.start/30,(cut.start+cut.blend)/30],[100/(cut.blend+1),100]);
            }
        }
        return layer;
    }
    function value(c,f) {
        var a=c.keys||[],k;
        if (!a.length) return c.value;
        if (a[0][0] >= f) return a[0][1];
        for (k=1;k<a.length;k++) if (a[k][0]>=f) {
            var u=(f-a[k-1][0])/(a[k][0]-a[k-1][0]);
            return a[k-1][1]+(a[k][1]-a[k-1][1])*u;
        }
        return a[a.length-1][1];
    }
    function animate(p,channels,frames,at) {
        var a=frames.slice(0),times=[],values=[],j,k,keys;
        for (j=0;j<channels.length;j++) {
            keys=channels[j].keys||[];
            for (k=0;k<keys.length;k++) a.push(keys[k][0]);
        }
        a.sort(function(x,y){return x-y;});
        if (!a.length) a.push(0);
        for (j=0;j<a.length;j++) if (!j||a[j]!==a[j-1]) {
            times.push(a[j]/30); values.push(at(a[j]));
        }
        linear(p,times,values);
    }
    function color(rgb) {return [rgb[0]/255,rgb[1]/255,rgb[2]/255];}
    function addText(spec) {
        var text=spec.text, layer=comp.layers.addText(text.body.replace(/\r?\n/g,"\r"));
        var src=layer.property("ADBE Text Properties").property("ADBE Text Document");
        var doc=src.value;
        doc.resetCharStyle();
        if (text.font) {try { doc.font=text.font; } catch(ignored) {}}
        doc.fontSize=text.size;doc.fauxBold=text.bold;
        doc.applyFill=true;doc.fillColor=color(text.fill);
        doc.applyStroke=text.stroke>0;
        if (text.stroke>0) {doc.strokeColor=color(text.outline);doc.strokeWidth=text.stroke*2;doc.strokeOverFill=false;}
        doc.tracking=Math.round(1000*text.spacing/text.size);
        doc.autoLeading=false;doc.leading=Math.max(1,text.size+text.leading);
        doc.justification=text.align==="center"?ParagraphJustification.CENTER_JUSTIFY:
            text.align==="right"?ParagraphJustification.RIGHT_JUSTIFY:ParagraphJustification.LEFT_JUSTIFY;
        src.setValue(doc);
        var rect=layer.sourceRectAtTime(0,false), group=layer.property("ADBE Transform Group");
        group.property("ADBE Anchor Point").setValue([0,rect.top+rect.height/2]);
        animate(group.property("ADBE Position"),[text.x,text.y],[],function(f){return [value(text.x,f),value(text.y,f)];});
        animate(group.property("ADBE Rotate Z"),[text.rotation],[],function(f){return value(text.rotation,f);});
        animate(group.property("ADBE Scale"),[text.scale],[],function(f){var s=value(text.scale,f);return [s,s];});
        var modes={screen:BlendingMode.SCREEN,add:BlendingMode.ADD,multiply:BlendingMode.MULTIPLY,overlay:BlendingMode.OVERLAY,
            soft:BlendingMode.SOFT_LIGHT,hard:BlendingMode.HARD_LIGHT,light:BlendingMode.LIGHTEN,dark:BlendingMode.DARKEN,diff:BlendingMode.DIFFERENCE};
        layer.blendingMode=modes[spec.mode]||BlendingMode.NORMAL;
        if (text.shadow>0) {
            var effects=layer.property("ADBE Effect Parade");
            if (effects.canAddProperty("ADBE Drop Shadow")) {
                var shadow=effects.addProperty("ADBE Drop Shadow");
                shadow.property(2).setValue(255*text.shadow/100);
                shadow.property(4).setValue(Math.max(1,text.size*0.04));
                shadow.property(5).setValue(Math.max(1,text.size*0.08));
            }
        }
        return layer;
    }
    function overlay(spec,prev,next) {
        if(spec.start>=seconds*30) return;
        var layer;
        if (spec.text) layer=addText(spec);
        else {
            layer=solid(spec.name,seconds);layer.adjustmentLayer=true;
            link(layer,0,0,spec.id);
        }
        layer.name=spec.name;layer.enabled=spec.enabled;
        var first=spec.start, last=spec.end, a=first,b=last+1,frames=[];
        var front=prev && prev.enabled && spec.enabled && prev.join && prev.join.next===spec.id?prev.join.frames:0;
        var back=next && next.enabled && spec.enabled && spec.join && spec.join.next===next.id?spec.join.frames:0;
        if (front) {a=Math.max(0,Math.floor(first-front/2));frames.push(a,first,first+Math.ceil(front/2));}
        if (back) {b+=Math.ceil(back/2);frames.push(last+1-Math.ceil(back/2),last+1,b);}
        layer.startTime=0;layer.inPoint=a/30;layer.outPoint=Math.min(seconds,b/30);
        // The product of two animated fades is nonlinear. Sample only the ramps.
        var f;
        if (spec.fadeIn || spec.fadeOut || front || back) {
            for(f=a;f<=Math.min(b,first+Math.max(spec.fadeIn,front));f++) frames.push(f);
            for(f=Math.max(a,last-Math.max(spec.fadeOut,back));f<=b;f++) frames.push(f);
        }
        animate(layer.property("ADBE Transform Group").property("ADBE Opacity"),[spec.opacity],frames,function(f){
            var u=Math.min(last,Math.max(first,f));
            var factor=Math.min(1,spec.fadeIn?(u-first)/spec.fadeIn:1,spec.fadeOut?(last-u)/spec.fadeOut:1);
            if(front)factor*=Math.min(1,Math.max(0,0.5+(f-first)/front));
            if(back)factor*=Math.min(1,Math.max(0,0.5+(last+1-f)/back));
            return value(spec.opacity,u)*factor;
        });
    }
    app.beginUndoGroup(product + t(" を読み込み"," Import"));
    try {
        comp=items.addComp(expand?entry.name:title,entry.width,entry.height,1,seconds,entry.fps);
        if (expand) {
            folder=items.addFolder(title+t(" 素材"," Assets"));
            for (i=0;i<book.cuts.length;i++) shot(find(book.cuts[i].scene),book.cuts[i]);
            for (i=book.layers.length-1;i>=0;i--) overlay(book.layers[i],book.layers[i-1],book.layers[i+1]);
        } else shot(entry,null);
        if (options.show!==false) comp.openInViewer();
        completed=true;
        return comp.id;
    } finally {
        if (!completed) {
            if (comp) comp.remove();
            for (i=created.length-1;i>=0;i--) created[i].remove();
            if (folder) folder.remove();
        }
        app.endUndoGroup();
    }
})
