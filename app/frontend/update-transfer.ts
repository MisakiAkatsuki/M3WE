// A retry can start only after both native commands have settled. A transfer
// can also be stopped while WebView is still registering the event listener.
type Progress = (id:number,bytes:number,total:number|null)=>void
type Native = {
  listen:(progress:Progress)=>Promise<()=>void>,
  fetch:(id:number)=>Promise<void>,
  cancel:(id:number)=>Promise<void>,
}
let sequence=Date.now()
export class UpdateTransfer {
  readonly id=++sequence
  private live=true
  private started=false
  private stopped?:Promise<void>
  private native:Native
  constructor(native:Native){this.native=native}
  stop(){
    if(!this.live)return
    this.live=false
    this.stopped=this.started?this.native.cancel(this.id).catch(()=>{}):Promise.resolve()
  }
  async run(report:(bytes:number,total?:number)=>void):Promise<string|undefined>{
    let release:(()=>void)|undefined
    let error:string|undefined
    try{
      release=await this.native.listen((id,bytes,total)=>{
        if(this.live && this.id===id)report(bytes,total||undefined)
      })
      if(this.live){
        this.started=true
        await this.native.fetch(this.id)
      }
    }catch(e){
      error=String(e)
    }finally{
      this.live=false
      release?.()
    }
    if(this.stopped){
      await this.stopped
      return 'cancelled'
    }
    return error
  }
}
