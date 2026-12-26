(function (mode, options, data, makeRig, refresh) {
    // Return ASCII data through the host's locale-dependent scripting bridge.
    var jp = app.isoLanguage.indexOf("ja") === 0, tag = "SM MMD Importer";
    var current = app.project.activeItem, active = current instanceof CompItem ? current : null;
    function t(ja, en) { return jp ? ja : en; }
    function sourceLink() {
        if (!active) return null;
        var selected = active.selectedLayers, found = null, i, layer, art;
        var count = selected.length || active.numLayers;
        for (i=0; i<count; i++) {
            layer = selected.length ? selected[i] : active.layer(i+1);
            if (!(layer instanceof AVLayer) || !(layer.source instanceof FootageItem)) continue;
            art=layer.source;
            if (art.comment.indexOf("MMD: ") !== 0 || !layer.property("ADBE Effect Parade").property(tag)) continue;
            if (found && found.id !== art.id) return null;
            found = art;
        }
        return found;
    }
    if (mode === "context") {
        var link = sourceLink();
        return link ? link.id + "|" + encodeURIComponent(link.comment.split(/[\r\n]/)[0].substr(5)) : "0|";
    }
    function strings(items, values) {
        var names=[], i;
        for (i=0;i<items.length;i++) if (items[i].selected) {
            names.push('"' + values[i].replace(/[\x00-\x1f"\\\u007f-\uffff]/g,function (c) {
                return "\\u" + ("0000" + c.charCodeAt(0).toString(16)).slice(-4);
            }) + '"');
        }
        return "[" + names.join(",") + "]";
    }
    function choose() {
        var win=new Window("dialog", t("VMD の読み込み","Import VMD"));
        win.orientation="column"; win.alignChildren=["fill","top"]; win.spacing=10; win.margins=16;
        var heading=win.add("statictext",undefined,new File(options.file).displayName+"    "+data.frames+" F    30 fps");
        heading.preferredSize.width=420; heading.helpTip=options.file;
        var destRow=win.add("group"), destination=null;
        destRow.add("statictext",undefined,t("読み込み先","Import Into")).preferredSize.width=80;
        if(active){
            destination=destRow.add("dropdownlist",undefined,
                [t("現在のコンポジション　","Current Composition   ")+active.name,t("新規コンポジション","New Composition")]);
            destination.preferredSize.width=330;
            destination.selection=0;
        } else {
            destRow.add("statictext",undefined,t("新規コンポジション","New Composition"));
        }
        var cam, light, pm, models=options.models, actor, names=[], bones, faces, k;
        if (data.camera || data.light) {
            var row=win.add("group");
            if (data.camera) {cam=row.add("checkbox",undefined,t("カメラ","Camera"));cam.value=true;}
            if (data.light) {light=row.add("checkbox",undefined,t("平行ライト","Parallel Light"));light.value=true;}
        }
        var model=data.bones.length || data.faces.length || data.switches;
        if (model && models.length) {
            var panel=win.add("panel",undefined,t("PMM のモデル","PMM Model"));
            panel.alignChildren=["fill","top"];panel.margins=12;
            pm=panel.add("checkbox",undefined,t("モデルにモーションを適用","Apply motion to the model"));
            pm.value=true;
            var selected=0;
            for (k=0;k<models.length;k++) {
                names.push(models[k].id+"   "+models[k].name);
                if(models[k].name===data.name)selected=k;
            }
            actor=panel.add("dropdownlist",undefined,names); actor.preferredSize.width=390; actor.selection=selected;
            var hint=panel.add("statictext",undefined,t("同じ素材を使うすべてのレイヤーに反映されます。","Applies to every layer that uses this source."));
            hint.preferredSize.width=390;
        }
        if (data.bones.length || data.faces.length) {
            var ctrl=win.add("panel",undefined,t("AE で編集するキー","Editable Keyframes"));
            ctrl.alignChildren=["fill","top"];ctrl.margins=12;
            var mac=File.fs==="Macintosh";
            var note=ctrl.add("group");
            note.orientation="column";note.alignChildren=["fill","top"];note.spacing=2;note.margins=0;
            note.add("statictext",undefined,t("選択したキーをヌルにコピーします。","Copy selected keys to null layers.")).preferredSize.width=390;
            note.add("statictext",undefined,t((mac?"\u2318":"Ctrl")+"＋クリックで複数選択できます。",
                (mac?"Command":"Ctrl")+"-click to select multiple items.")).preferredSize.width=390;
            var grid=ctrl.add("group");grid.alignChildren=["fill","fill"];
            function list(label,values) {
                var col=grid.add("group");col.orientation="column";col.alignChildren=["fill","top"];
                col.add("statictext",undefined,label+"  ("+values.length+")");
                var box=col.add("listbox",undefined,values,{multiselect:true});
                box.preferredSize=[data.bones.length && data.faces.length ? 190 : 390,155];
                return box;
            }
            if(data.bones.length)bones=list(t("ボーン","Bones"),data.bones);
            if(data.faces.length)faces=list(t("モーフ","Morphs"),data.faces);
            if(!pm && !cam && !light) {
                if(bones)bones.items[0].selected=true;
                else faces.items[0].selected=true;
            }
        }
        if (!cam && !light && !pm && !bones && !faces)
            throw new Error(t("読み込めるカメラ、ライト、ボーン、モーフがありません。","No supported VMD channels."));
        var buttons=win.add("group"); buttons.alignment="right";
        var ok=buttons.add("button",undefined,t("読み込み","Import"),{name:"ok"});
        buttons.add("button",undefined,t("キャンセル","Cancel"),{name:"cancel"});
        function hasItems(list) {return list && list.selection && list.selection.length>0;}
        function update() {
            if(destination)destination.helpTip=destination.selection.text;
            if (pm) {
                pm.enabled=!!destination && destination.selection.index===0;
                actor.enabled=pm.enabled && pm.value;
                actor.helpTip=actor.selection.text;
                hint.enabled=actor.enabled;
            }
            ok.enabled=!!((pm && actor.enabled) || (cam && cam.value) || (light && light.value) || hasItems(bones) || hasItems(faces));
        }
        if(destination)destination.onChange=update;
        if(actor)actor.onChange=update;
        if(cam)cam.onClick=update;if(light)light.onClick=update;if(pm)pm.onClick=update;
        if(bones)bones.onChange=update;if(faces)faces.onChange=update;
        update();win.center();if(win.show()!==1)return "cancel";
        var into=destination && destination.selection.index===0 ? active : null;
        var record=pm && actor.enabled ? models[actor.selection.index].id : 0;
        var pick='{"camera":'+!!(cam && cam.value)+',"light":'+!!(light && light.value)+
            ',"bones":'+(bones?strings(bones.items,data.bones):"[]")+
            ',"faces":'+(faces?strings(faces.items,data.faces):"[]")+'}';
        return [into?into.id:0,into?into.width:1920,into?into.height:1080,record,data.frames,pick].join("|");
    }
    if(mode==="choose")return choose();
    if(mode!=="apply")throw new Error("VMD");
    var comp=options.comp ? app.project.itemByID(options.comp) : null;
    if(options.comp && (!(comp instanceof CompItem) || comp.width!==options.w || comp.height!==options.h))
        throw new Error(t("読み込み先のコンポジションを選び直してください。","Select the target composition again."));
    var duration=options.frames/30;
    if(duration>10800)throw new Error(t("AEのコンポジションの長さを超えています。","VMD exceeds the AE composition limit."));
    var made=[], original=comp ? comp.duration : 0, source=null, saved, done=false, filename=new File(options.file).fsName;
    function keys(prop, times, values) {
        prop.setValuesAtTimes(times,values);
        for(var i=1;i<=prop.numKeys;i++)prop.setInterpolationTypeAtKey(i,KeyframeInterpolationType.LINEAR);
    }
    function control(type, track) {
        var node=comp.layers.addNull(comp.duration);
        made.push(node);
        node.name=(type==="B"?t("ボーン","Bone"):t("モーフ","Morph"))+"  "+track.name;
        var label="MMD-VMD/1|"+type+"|"+encodeURIComponent(track.name)+"|"+encodeURIComponent(filename);
        node.comment=label;
        if(node.comment!==label)throw new Error(t("VMDへのパスが長すぎます。","VMD path too long."));
        node.startTime=0;node.inPoint=0;node.outPoint=comp.duration;
        var time=[], value=[], ax=[], ay=[], az=[], k, a;
        if (type==="B") {
            node.threeDLayer=true;
            var g=node.property("ADBE Transform Group");
            for(k=0;k<track.keys.length;k++){
                a=track.keys[k]; time.push(a[0]/30);
                value.push([comp.width/2+a[1][0],comp.height/2+a[1][1],a[1][2]]);
                ax.push(a[2][0]);ay.push(a[2][1]);az.push(a[2][2]);
            }
            keys(g.property("ADBE Position"),time,value);
            keys(g.property("ADBE Rotate X"),time,ax);
            keys(g.property("ADBE Rotate Y"),time,ay);
            keys(g.property("ADBE Rotate Z"),time,az);
        } else {
            var fx=node.property("ADBE Effect Parade").addProperty("ADBE Slider Control");
            fx.name=track.name+" (%)";
            for(k=0;k<track.keys.length;k++){a=track.keys[k];time.push(a[0]/30);value.push(a[1]);}
            keys(fx.property(1),time,value);
        }
    }
    app.beginUndoGroup(t("VMDを読み込み","Import VMD"));
    try {
        if(!comp)comp=app.project.items.addComp(new File(filename).displayName.replace(/\.vmd$/i,""),options.w,options.h,1,duration,30);
        if(comp.duration<duration)comp.duration=duration;
        var i, linkedLayers=[];
        if(options.actor){
            source=app.project.itemByID(options.source);
            if(!source || !(source instanceof FootageItem) || source.comment.split(/[\r\n]/)[0]!=="MMD: "+options.path)
                throw new Error(t("PMMのレイヤーを選び直してください。","Select the PMM layer again."));
            saved=source.comment;
            var line="VMD "+options.actor+" 0 "+filename, rows=saved.split(/[\r\n]+/), present=false;
            for(i=1;i<rows.length;i++)if(rows[i]===line)present=true;
            if(!present)rows.push(line);
            if(rows.length>129)throw new Error(t("モーションの参照数が上限に達しました。","Too many linked motions."));
            source.comment=rows.join("\r");
            if(source.comment.replace(/[\r\n]+/g,"\r")!==rows.join("\r"))
                throw new Error(t("VMDへのパスが長すぎます。","VMD path too long."));
            for(i=1;i<=comp.numLayers;i++){
                var layer=comp.layer(i);
                if(layer instanceof AVLayer && layer.source && layer.source.id===source.id &&
                    !layer.locked && layer.outPoint>=original-0.00001 && layer.outPoint<duration) {
                    linkedLayers.push([layer,layer.outPoint]);layer.outPoint=duration;
                }
            }
            if(refresh(source.id,"MMD")!=="updated")throw new Error(t("PMMを更新できません。","Could not refresh the PMM."));
        }
        for(i=data.faces.length-1;i>=0;i--)control("F",data.faces[i]);
        for(i=data.bones.length-1;i>=0;i--)control("B",data.bones[i]);
        if(!options.actor && !data.rig && !made.length)throw new Error(t("読み込む項目を選択してください。","Select VMD channels to import."));
        if(data.rig) makeRig(data.rig,comp.id,0,1/30,Math.max(duration,comp.duration),"MMD");
        done=true;
        if(options.show!==false)comp.openInViewer();
        return comp.id;
    } finally {
        if(!done){
            if(source && saved!==undefined)source.comment=saved;
            for(var n=linkedLayers.length-1;n>=0;--n)linkedLayers[n][0].outPoint=linkedLayers[n][1];
            for(var j=made.length-1;j>=0;--j){
                var solid=made[j].source;made[j].remove();
                if(solid && !solid.usedIn.length)solid.remove();
            }
            if(comp){if(!options.comp)comp.remove();else comp.duration=original;}
        }
        app.endUndoGroup();
    }
})
