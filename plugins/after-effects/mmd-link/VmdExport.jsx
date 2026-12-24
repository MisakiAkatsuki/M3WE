(function (settings) {
    var jp=app.isoLanguage.indexOf("ja")===0;
    function t(ja,en){return jp?ja:en;}
    var comp=app.project.activeItem;
    if(!(comp instanceof CompItem))throw new Error(t("コンポジションを開いてください。","Open a composition."));
    var selected=comp.selectedLayers, tracks=[], camera=false, light=false, i, layer;
    for(i=0;i<selected.length;i++){
        var fields=selected[i].comment.split("|");
        if(fields.length===4 && fields[0]==="MMD-VMD/1" && (fields[1]==="B" || fields[1]==="F"))
            tracks.push({node:selected[i],type:fields[1],name:decodeURIComponent(fields[2]),file:fields[3]});
    }
    for(i=1;i<=comp.numLayers;i++){
        layer=comp.layer(i);
        if(!layer.enabled)continue;
        if(layer instanceof CameraLayer)camera=true;
        if(layer instanceof LightLayer && layer.lightType===LightType.PARALLEL)light=true;
    }
    if(!camera && !light && !tracks.length)throw new Error(t("カメラか平行ライトを有効にするか、VMDから取り出したヌルを選択してください。",
        "Enable a camera or parallel light, or select a null imported from VMD."));
    function choose(){
        var win=new Window("dialog",t("VMD の書き出し","Export VMD"));
        win.alignChildren=["fill","top"];win.margins=16;win.spacing=10;
        var rig=win.add("radiobutton",undefined,t("カメラ・ライト","Camera and light"));
        var panel=win.add("group");panel.margins=[20,0,0,0];
        var cam=panel.add("checkbox",undefined,t("アクティブカメラ","Active camera"));
        var sun=panel.add("checkbox",undefined,t("平行ライト","Parallel light"));
        cam.enabled=cam.value=camera;sun.enabled=sun.value=light;
        var row=win.add("group");row.margins=[20,0,0,0];
        row.add("statictext",undefined,t("範囲","Range"));
        var region=row.add("dropdownlist",undefined,[t("ワークエリア","Work area"),t("コンポジション全体","Entire composition")]);
        region.selection=0;region.preferredSize.width=226;
        var model=win.add("radiobutton",undefined,t("選択したボーン・モーフ","Selected bones and morphs")+"  ("+tracks.length+")");
        model.enabled=tracks.length>0;rig.enabled=camera||light;
        model.value=model.enabled;rig.value=!model.enabled;
        var hint=win.add("statictext",undefined,"",{multiline:true});hint.preferredSize=[380,44];
        var buttons=win.add("group");buttons.alignment="right";
        var ok=buttons.add("button",undefined,t("名前を付けて保存…","Save As…"),{name:"ok"});
        buttons.add("button",undefined,t("キャンセル","Cancel"),{name:"cancel"});
        function update(){
            panel.enabled=row.enabled=rig.value;
            hint.text=rig.value?t("範囲の先頭を 0 F として 30 fps で記録します。\n平行ライトは各フレームで最上段の有効なものを使います。",
                "The range starts at frame 0 and uses 30 fps.\nOnly the topmost active parallel light is exported."):
                t("選択した項目のキーをすべて更新します。\n他の項目は元の VMD から引き継ぎます。",
                  "Replace all keys on the selected channels.\nKeep the other channels from the original VMD.");
            ok.enabled=model.value || cam.value || sun.value;
        }
        rig.onClick=function(){model.value=false;rig.value=true;update();};
        model.onClick=function(){rig.value=false;model.value=true;update();};
        sun.onClick=cam.onClick=update;update();win.center();
        if(win.show()!==1)return null;
        return {model:model.value,camera:cam.value,light:sun.value,work:region.selection.index===0};
    }
    var opt=settings || choose();
    if(!opt)return "cancel";
    if(!opt.model)return ["R",comp.id,+opt.camera,+opt.light,+opt.work].join("|");
    if(!tracks.length)throw new Error(t("編集したヌルを選択してください。","Select imported nulls."));
    function quoted(s){
        return '"'+s.replace(/[\x00-\x1f"\\\u007f-\uffff]/g,function(c){
            return "\\u"+("0000"+c.charCodeAt(0).toString(16)).slice(-4);
        })+'"';
    }
    function channels(track){
        var node=track.node;
        if(track.type==="F"){
            var fx=node.property("ADBE Effect Parade").property("ADBE Slider Control");
            if(!fx)throw new Error(t("モーフのスライダーがありません。","Missing morph slider."));
            return [fx.property(1)];
        }
        var g=node.property("ADBE Transform Group"),p=g.property("ADBE Position");
        if(!node.threeDLayer || p.dimensionsSeparated)throw new Error(t("ボーンは3Dで、位置の次元を統合してください。","Use 3D layers with unified position dimensions."));
        return [p,g.property("ADBE Rotate X"),g.property("ADBE Rotate Y"),g.property("ADBE Rotate Z")];
    }
    function values(track){
        var props=channels(track), list=[], frameMap={}, a,k, time,f, result=[], val;
        for(a=0;a<props.length;a++){
            for(k=1;k<=props[a].numKeys;k++){
                time=props[a].keyTime(k);f=Math.round(time*30);
                if(f<0 || f>1000000)throw new Error(t("VMDの範囲外にキーがあります。","Key outside the VMD range."));
                var id="t"+f;
                if(frameMap[id]===undefined){frameMap[id]=time;list.push(f);}
                else if(Math.abs(frameMap[id]-time)>0.000001)
                    throw new Error(t("30 fpsで同じフレームに複数のキーがあります。","Several keys fall on the same 30 fps frame.")+" "+track.name+"  "+f+" F");
            }
        }
        if(!list.length){list.push(0);frameMap.t0=0;}
        list.sort(function(a,b){return a-b;});
        for(k=0;k<list.length;++k){
            f=list[k];time=frameMap["t"+f];
            val=props[0].valueAtTime(time,false);
            if(track.type==="F")result.push("["+f+","+val+"]");
            else {
                var xyz=[val[0]-comp.width/2,val[1]-comp.height/2,val[2]];
                var angles=[props[1].valueAtTime(time,false),props[2].valueAtTime(time,false),props[3].valueAtTime(time,false)];
                result.push("["+f+",["+xyz.join(",")+"],["+angles.join(",")+"]]");
            }
        }
        return quoted(track.name)+":["+result.join(",")+"]";
    }
    var file=tracks[0].file, bones=[], faces=[], seen={};
    for(i=0;i<tracks.length;i++){
        var tr=tracks[i], index=tr.type+"."+tr.name;
        if(tr.file!==file)throw new Error(t("同じVMDから取り出したヌルを選択してください。","Select nulls from one VMD file."));
        if(seen[index])throw new Error(t("同じ項目が複数選択されています。","Duplicate channel.")+" "+tr.name);
        seen[index]=true;
        (tr.type==="B"?bones:faces).push(values(tr));
    }
    return "M|"+file+'|{"bones":{'+bones.join(",")+'},"faces":{'+faces.join(",")+"}}";
})
