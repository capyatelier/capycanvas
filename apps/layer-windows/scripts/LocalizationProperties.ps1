function Header-MenuCaption($Button,[string]$Expected,[double]$Density=1,$Padding=$null){
 $box=$Button.Current.BoundingRectangle
 $texts=@($Button.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object {!$_.Current.IsOffscreen -and ($_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Text -or $_.Current.ClassName -eq 'TextBlock')})
 $providers=@()
 foreach($text in $texts){
  if($Button.Current.ControlType -eq [System.Windows.Automation.ControlType]::MenuItem){
   $owner=[System.Windows.Automation.TreeWalker]::RawViewWalker.GetParent($text)
   while($owner -and $owner.Current.ControlType -ne [System.Windows.Automation.ControlType]::MenuItem){$owner=[System.Windows.Automation.TreeWalker]::RawViewWalker.GetParent($owner)}
   if(!$owner -or ($owner.GetRuntimeId() -join ':') -ne ($Button.GetRuntimeId() -join ':')){continue}
  }
  $caption=$text.Current.BoundingRectangle;$bounds=$box;$bounds.Inflate(1,1)
  if($text.Current.Name -ne $Expected -or $caption.Width -le 0 -or $caption.Height -le 0 -or !$bounds.Contains($caption)){return}
  if($null -ne $Padding -and [Math]::Abs(($box.Width-$caption.Width)/$Density-$Padding) -gt 1){return}
  $providers+=[pscustomobject]@{runtime_id=($text.GetRuntimeId() -join ':');name=$text.Current.Name;bounds=$caption.ToString()}
 }
 [pscustomobject]@{observable=($texts.Count -gt 0);caption_current=$(if($texts.Count){$true}else{$null});providers=$providers;visual_review='required'}
}

function Header-MenuState($View,$Identities){
 $specs=@($View.application_menus);$density=[CapyRowPointer]::GetDpiForWindow([IntPtr]$script:current.hwnd)/96.
 $entries=@($View.header.model.zones|ForEach-Object {$_}|Where-Object {$_.item.kind -eq 'menu_labels'})
 if($entries.Count -ne 1 -or $View.header.editing){throw 'Menu localization requires the ordinary title bar'}
 $hit=@{widths=$null;presentation=$null;captions=$null;compact=$false}
 try{
 Wait-Until {
  $widths=@{};$buttons=@{};$captions=@{};$right=$null
  try{$titlebar=Control 'title-bar';$presentation=$titlebar.Current.ItemStatus|ConvertFrom-Json}catch{return $false}
  $metric=@($presentation.metrics|Where-Object id -eq $entries[0].id)
  $geometry=@($presentation.geometry.items|Where-Object id -eq $entries[0].id)
  $actual=@($presentation.actual_items|Where-Object id -eq $entries[0].id)
  if($metric.Count -ne 1 -or $geometry.Count -ne 1 -or $actual.Count -ne 1 -or $metric[0].width -le 0){return $false}
  $compact=@($presentation.geometry.compact) -contains $entries[0].id
  $expectedWidth=if($compact){@($View.header.sizes|Where-Object id -eq $View.header.model.size)[0].tile}else{$metric[0].width}
  if($expectedWidth -le 0 -or [Math]::Abs($expectedWidth-$geometry[0].bounds.width) -gt 1 -or [Math]::Abs($expectedWidth-$actual[0].bounds.width) -gt 1){return $false}
  foreach($axis in @('x','y','width','height')){if([Math]::Abs($geometry[0].bounds.$axis-$actual[0].bounds.$axis) -gt 1){return $false}}
  $origin=$titlebar.Current.BoundingRectangle;$group=$actual[0].bounds
  if($origin.IsEmpty -or $origin.Width -le 0 -or $origin.Height -le 0 -or $group.width -le 0 -or $group.height -le 0){return $false}
  $groupBounds=[Windows.Rect]::new($origin.Left+$group.x*$density,$origin.Top+$group.y*$density,$group.width*$density,$group.height*$density)
  $groupBounds.Inflate(1,1)
  if($compact){
   $button=Find 'application-menus' -Visible -Type ([System.Windows.Automation.ControlType]::Button)
   if(!$button -or $button.Current.ProcessId -ne $review.Id -or $button.Current.Name -ne (Catalog-Text $View.windows_active_tag 'native-header-menus' 'common')){return $false}
   $box=$button.Current.BoundingRectangle
   if($box.Width -le 0 -or $box.Height -le 0 -or !$groupBounds.Contains($box)){return $false}
   $native=@{x=($box.Left-$origin.Left)/$density;y=($box.Top-$origin.Top)/$density;width=$box.Width/$density;height=$box.Height/$density}
   foreach($axis in @('x','y','width','height')){if([Math]::Abs($native[$axis]-$group.$axis) -gt 1){return $false}}
   $buttons.menus=$box;$widths.menus=$box.Width/$density
  }else{
  foreach($spec in $specs){
   $button=Find ('application-menu-'+$spec.id) -Visible -Type ([System.Windows.Automation.ControlType]::Button)
   if(!$button -or $button.Current.Name -ne $spec.label){return $false}
   $box=$button.Current.BoundingRectangle
   if($box.Width -le 0 -or $box.Height -le 0 -or ($null -ne $right -and $box.Left -lt $right-1)){return $false}
   $caption=Header-MenuCaption $button $spec.label $density 16
   if(!$caption){return $false}
   $captions[$spec.id]=$caption
   $buttons[$spec.id]=$box;$widths[$spec.id]=$box.Width/$density;$right=$box.Right
  }
  }
  foreach($buttonBounds in $buttons.Values){if(!$groupBounds.Contains($buttonBounds)){return $false}}
  $hit.widths=$widths;$hit.presentation=$presentation;$hit.captions=$captions;$hit.compact=$compact;$true
 } 'Retained application menus did not present their current shared captions and measured geometry' 15
 } catch{
  try{
   function Header-DiagnosticElement($Element){
    $value=$Element.Current
    [ordered]@{runtime_id=($Element.GetRuntimeId() -join ':');automation_id=$value.AutomationId;name=$value.Name;type=$value.ControlType.ProgrammaticName;class=$value.ClassName;process_id=$value.ProcessId;hwnd=$value.NativeWindowHandle;offscreen=$value.IsOffscreen;enabled=$value.IsEnabled;control_element=$value.IsControlElement;content_element=$value.IsContentElement;bounds=$value.BoundingRectangle.ToString()}
   }
   $buttons=@(foreach($spec in $specs){
    $id='application-menu-'+$spec.id
    $condition=[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$id)
    $matches=@($root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition))
    @{expected_id=$id;expected_caption=$spec.label;matches=@(foreach($element in $matches){@{element=(Header-DiagnosticElement $element);descendants=@(foreach($child in $element.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)){Header-DiagnosticElement $child})}})}
   })
   $title=Find 'title-bar' -Within $root
   $presentation=$null;$presentationRaw=$null
   if($title){$presentationRaw=$title.Current.ItemStatus;try{$presentation=$presentationRaw|ConvertFrom-Json}catch{}}
   $currentView=Model
   [ordered]@{utc=[DateTime]::UtcNow.ToString('o');error='Retained application menus did not present their current shared captions and measured geometry';deadline_seconds=15;expected_view_tag=$View.windows_active_tag;current_view_tag=$currentView.windows_active_tag;owned_process_id=$review.Id;retained_hwnd=$script:current.hwnd;dpi=96*$density;window=(Header-DiagnosticElement $root);shared_menus=@($specs|Select-Object id,label);current_shared_menus=@($currentView.application_menus|Select-Object id,label);header_model=$currentView.header;menu_entries=$entries;expected_identities=$Identities;native_buttons=$buttons;titlebar=$(if($title){Header-DiagnosticElement $title}else{$null});titlebar_presentation=$presentation;titlebar_presentation_raw=$presentationRaw}|ConvertTo-Json -Depth 40|Set-Content -LiteralPath (Join-Path $run 'header-menu-failure-diagnostic.json') -Encoding utf8
  }catch{
   ($_|Out-String)|Set-Content -LiteralPath (Join-Path $run 'header-menu-diagnostic-error.txt') -Encoding utf8
  }
  throw
 }
 if(!$hit.compact){Check-Identities $Identities}
 if(!$root.Current.Name.EndsWith(' · '+(Catalog-Text $View.windows_active_tag 'common-app-name' 'common'))){throw 'The retained window title did not use the current app name'}
 [pscustomobject]@{tag=$View.windows_active_tag;labels=@($specs|Select-Object id,label);widths=$hit.widths;presentation=$hit.presentation;compact=$hit.compact;caption_observations=$hit.captions;visual_review='Required: inspect raw menu captions and fit; missing text providers do not establish a visual pass'}
}

function Header-MenuSurface{
 Use-Window $second
 if(!(Model).preferences){Menu-Command 'edit' 'settings'}
 Invoke-Id 'preference-page-appearance';Language-Choice 1|Out-Null
 Wait-Until {(Model $first).windows_active_tag -eq 'en'} 'Menu baseline did not adopt English' 30
 Use-Window $first
 $root.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Maximized)
 Wait-Until {$root.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Current.WindowVisualState -eq [System.Windows.Automation.WindowVisualState]::Maximized} 'Menu localization window did not maximize' 15
 $baseline=Fresh-Model $first 'en';$document=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$baseline.windows_gpu_generation
 $identities=Native-Identities @($baseline.application_menus|ForEach-Object {'application-menu-'+$_.id})
 $baseline=Header-MenuState $baseline $identities;$evidence=@($baseline);$largest=0
 $indices=@(1..$shippedTags.Count)
 if($LanguageLimit -gt 0){$indices=@($indices|Select-Object -First $LanguageLimit)}
 foreach($index in ($indices+@(1))){
  Use-Window $second;$choice=Language-Choice $index
  Wait-Until {(Model $first).windows_active_tag -eq $choice.tag} 'Retained header did not adopt the new context' 30
  Use-Window $first;$view=Fresh-Model $first $choice.tag
  if(($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu){throw 'Menu language publication changed document or GPU ownership'}
  $current=Header-MenuState $view $identities;$evidence+=$current
  $width=($current.widths.Values|Measure-Object -Sum).Sum
  if($choice.tag -in @('en','de','ja','vi','th') -or $width -gt $largest -or @($current.caption_observations.Values|Where-Object {!$_.observable}).Count){Capture-Window $first ('header-menus-'+$evidence.Count+'-'+$choice.tag)}
  $largest=[Math]::Max($largest,$width)
  Application-Menu 'view'
  $fit=@($view.state.commands|Where-Object id -eq 'fit_canvas')[0]
  Wait-Until {
   $command=Find 'fit_canvas' -Visible
   if(!$command -or $command.Current.Name -ne $fit.label){return $false}
   if($current.compact){
    $bottom=$null
    foreach($spec in $view.application_menus){
     $heading=Find $spec.label -Name -Visible -Type ([System.Windows.Automation.ControlType]::MenuItem)
     if(!$heading -or $heading.Current.ProcessId -ne $review.Id){return $false}
     $box=$heading.Current.BoundingRectangle
     if($box.Width -le 0 -or $box.Height -le 0 -or ($null -ne $bottom -and $box.Top -lt $bottom-1)){return $false}
     $caption=Header-MenuCaption $heading $spec.label
     if(!$caption){return $false}
     $current.caption_observations[$spec.id]=$caption
     $bottom=$box.Bottom
    }
   }
   $true
  } 'Retained menu did not open its current shared command copy' 10
  if($current.compact){Capture-Window $first ('header-menus-compact-'+$evidence.Count+'-'+$choice.tag)}
  Key 27;Wait-Until {!(Find 'fit_canvas' -Visible)} 'Retained application menu did not dismiss' 10
 }
 foreach($id in $baseline.widths.Keys){if([Math]::Abs($current.widths[$id]-$baseline.widths[$id]) -gt 1){throw 'Returning to English retained another locale menu width'}}
 $evidence|ConvertTo-Json -Depth 30|Set-Content (Join-Path $run 'retained-header-menus.json')
}

function Blend-CaptionRecord($Box){
 if($Box.Current.ProcessId -ne $review.Id){throw 'Blend control is outside the owned process'}
 $selected=Selected-Option $Box
 if(!$selected -or $selected.Current.ProcessId -ne $review.Id){throw 'Blend choice has no owned selected item'}
 $bounds=$Box.Current.BoundingRectangle
 $texts=@(foreach($node in $Box.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)){
  $value=$node.Current
  if($value.ControlType -eq [System.Windows.Automation.ControlType]::Text -or $value.ClassName -eq 'TextBlock'){
   $rect=$value.BoundingRectangle
   [pscustomobject]@{runtime_id=($node.GetRuntimeId() -join ':');name=$value.Name;class=$value.ClassName;offscreen=$value.IsOffscreen;bounds=$rect.ToString();visible_in_combo=(!$value.IsOffscreen -and !$rect.IsEmpty -and $rect.Width -gt 0 -and $rect.Height -gt 0 -and $bounds.Contains($rect))}
  }
 })
 [pscustomobject]@{combo_id=($Box.GetRuntimeId() -join ':');combo_name=$Box.Current.Name;combo_bounds=$bounds.ToString();expanded=$Box.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Current.ExpandCollapseState.ToString();selected_id=($selected.GetRuntimeId() -join ':');selected_name=$selected.Current.Name;selected_offscreen=$selected.Current.IsOffscreen;selected_bounds=$selected.Current.BoundingRectangle.ToString();texts=$texts}
}
function Blend-CaptionSurface{
 Use-Window $second
 if(!(Model).preferences){Menu-Command 'edit' 'settings'}
 Invoke-Id 'preference-page-appearance';Language-Choice 1|Out-Null
 $japanese=1+[Array]::IndexOf($shippedTags,'ja')
 if($japanese -lt 1){throw 'The shipped Japanese language is unavailable'}
 Wait-Until {(Model $first).windows_active_tag -eq 'en'} 'Blend baseline did not adopt English' 30
 Use-Window $first
 $root.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Maximized)
 Wait-Until {$root.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Current.WindowVisualState -eq [System.Windows.Automation.WindowVisualState]::Maximized} 'Blend proof window did not maximize' 15
 Menu-Command 'file' 'open_document';Choose-Path (Join-Path $repo 'crates/layer-core/tests/fixtures/shared-image-f64-builtin.capy')
 Wait-Canvas {@((Model).state.layers|Where-Object object).Count -eq 3 -and (Model).brush_ready} 'Blend image fixture did not prepare' 90
 $layer=@((Model).state.layers|Where-Object object)[0].id
 Invoke-Id "layer-$layer-name";Property-Panel 'properties'
 Wait-Until {$view=Fresh-Model $first 'en';$view.state.layer_properties.layer -eq $layer -and !$view.state.document_file.busy} 'Selected image Properties did not finish adoption' 30
 $box=Control 'property-blend' -Arranged;$baseline=Fresh-Model $first 'en'
 if($actualTextScale -gt 1.01){
  $opacity=@($baseline.state.layer_properties.controls|Where-Object key -eq 'opacity')[0]
  $number=Control 'number-root-property-opacity' -Arranged
  $caption=Control $opacity.label -Name -Within $number -Type ([System.Windows.Automation.ControlType]::Text) -Arranged
  $entry=Control 'property-opacity' -Within $number -Arranged
  $scale=[CapyRowPointer]::GetDpiForWindow([IntPtr]$first.hwnd)/96.
  $numberBounds=Native-Bounds 'number-root-property-opacity' $scale
  $captionBounds=Native-Bounds 'number-caption-property-opacity' $scale
  $entryBounds=Native-Bounds 'property-opacity' $scale
  $fontSize=$null;$textPattern=$null
  if($caption.TryGetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern,[ref]$textPattern)){
   $attribute=$textPattern.DocumentRange.GetAttributeValue([System.Windows.Automation.TextPattern]::FontSizeAttribute)
   if($attribute -is [double]){$fontSize=$attribute}
  }
  @{system_text_scale=$actualTextScale;dpi=96*$scale;field=$numberBounds;caption=$captionBounds;entry=$entryBounds;native_font_size=$fontSize}|ConvertTo-Json -Depth 6|Set-Content (Join-Path $run 'large-text-number-geometry.json')
  Capture-Window $first 'large-text-number-caption'
  if($captionBounds.Height/$scale -le 20.5 -or ($fontSize -and $captionBounds.Height -lt $fontSize*4./3.*$scale-1)){throw 'Large text clips the stacked numeric caption'}
  if([Math]::Abs($entryBounds.Bottom-$numberBounds.Bottom) -gt 1 -or [Math]::Abs($entryBounds.Right-$numberBounds.Right) -gt 1){throw 'Large-text numeric readout does not retain bottom and trailing alignment'}
  $entry.SetFocus();Wait-Until {$entry.Current.HasKeyboardFocus} 'Large-text numeric editor did not take focus'
  $editingBounds=Native-Bounds 'property-opacity' $scale
  @{readout=$entryBounds;editing=$editingBounds;dpi=96*$scale}|ConvertTo-Json -Depth 5|Set-Content (Join-Path $run 'large-text-number-editing-geometry.json')
  if([Math]::Abs($editingBounds.Width-68*$scale) -gt 1 -or [Math]::Abs($editingBounds.Height-$entryBounds.Height) -gt 1 -or [Math]::Abs($editingBounds.Right-$entryBounds.Right) -gt 1 -or [Math]::Abs($editingBounds.Bottom-$entryBounds.Bottom) -gt 1){throw 'Large-text editor changes readout bottom or trailing alignment'}
  Capture-Window $first 'large-text-number-editor'
  $box.SetFocus();Wait-Until {!$entry.Current.HasKeyboardFocus} 'Large-text unchanged draft did not finish'
 }
 $field=@($baseline.state.layer_properties.controls|Where-Object key -eq 'blend')[0]
 if($field.kind.kind -ne 'choice' -or $field.value.value -ne 0){throw 'Image Properties did not expose the unchanged Normal blend choice'}
 $comboId=$box.GetRuntimeId() -join ':';$optionId=(Selected-Option $box).GetRuntimeId() -join ':';$rawIndex=$field.value.value
 $document=$baseline.state.document_file|ConvertTo-Json -Depth 30 -Compress;$gpu=$baseline.windows_gpu_generation;$values=Property-Values $baseline
 $records=@();$issues=@();$ordinal=0
 foreach($index in @(1,$japanese,1)){
  $ordinal++;Use-Window $second;$choice=Language-Choice $index
  Wait-Until {(Model $first).windows_active_tag -eq $choice.tag} 'Blend window did not adopt the current language' 30
  Use-Window $first;$view=Fresh-Model $first $choice.tag
  $field=@($view.state.layer_properties.controls|Where-Object key -eq 'blend')[0];$expected=$field.kind.options[$rawIndex]
  if($field.value.value -ne $rawIndex -or $expected -ne (Catalog-Text $choice.tag 'resources-blend-normal' 'resources')){throw 'Shared blend choice did not retain its semantic index/current canonical label'}
  if(($view.state.document_file|ConvertTo-Json -Depth 30 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu -or (Property-Values $view) -ne $values){
   @{expected_document=$document;actual_document=($view.state.document_file|ConvertTo-Json -Depth 30 -Compress);expected_gpu=$gpu;actual_gpu=$view.windows_gpu_generation;expected_properties=$values;actual_properties=(Property-Values $view);tag=$choice.tag;ordinal=$ordinal}|ConvertTo-Json -Depth 40|Set-Content (Join-Path $run 'blend-owner-failure.json')
   throw 'Language publication changed authored Properties values or document/GPU ownership'
  }
  $box=Control 'property-blend' -Arranged
  Wait-Until {$box.Current.Name -eq $field.label} 'Blend control accessibility label did not acknowledge the language' 15
  $closed=Blend-CaptionRecord $box
  if($closed.expanded -ne 'Collapsed'){throw 'Blend caption proof requires a closed native combo'}
  $name=('blend-caption-{0:D2}-{1}' -f $ordinal,$choice.tag)
  Capture-Window $first ($name+'-collapsed')
  $afterCapture=Blend-CaptionRecord $box
  $popup=@{options=@();selected=$null;index=-1};$pattern=$box.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
  try{
   $pattern.Expand()
   Wait-Until {
    $popup.selected=Selected-Option $box;$bounds=$popup.selected.Current.BoundingRectangle
    if($popup.selected.Current.IsOffscreen -or $bounds.IsEmpty -or $bounds.Width -le 0 -or $bounds.Height -le 0){return $false}
    $popup.options=@($box.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::ListItem)))
    $ids=@($popup.options|ForEach-Object {$_.GetRuntimeId() -join ':'});$popup.index=[Array]::IndexOf($ids,($popup.selected.GetRuntimeId() -join ':'))
    $popup.index -ge 0 -and $pattern.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Expanded
   } 'Blend popup did not arrange its retained selected item' 15
   $opened=Blend-CaptionRecord $box
   $selectedBounds=$popup.selected.Current.BoundingRectangle
   $selectedTexts=@(foreach($node in $popup.selected.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)){
    $value=$node.Current
    if($value.ControlType -eq [System.Windows.Automation.ControlType]::Text -or $value.ClassName -eq 'TextBlock'){
     $rect=$value.BoundingRectangle
     [pscustomobject]@{name=$value.Name;offscreen=$value.IsOffscreen;bounds=$rect.ToString();runtime_id=($node.GetRuntimeId() -join ':');arranged=(!$rect.IsEmpty -and $rect.Width -gt 0 -and $rect.Height -gt 0);contained_in_selected=$selectedBounds.Contains($rect)}
    }
   })
   Capture-Window $first ($name+'-popup')
   if($pattern.Current.ExpandCollapseState -ne [System.Windows.Automation.ExpandCollapseState]::Expanded){throw 'The blend popup closed before its composed capture completed'}
  }finally{
   if($pattern.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Expanded){$pattern.Collapse()}
  }
  Wait-Until {$pattern.Current.ExpandCollapseState -eq [System.Windows.Automation.ExpandCollapseState]::Collapsed} 'Blend popup did not close' 10
  $afterPopup=Blend-CaptionRecord $box;Capture-Window $first ($name+'-after-popup')
  $ending=Fresh-Model $first $choice.tag;$endingField=@($ending.state.layer_properties.controls|Where-Object key -eq 'blend')[0]
  if($endingField.value.value -ne $rawIndex -or ($ending.state.document_file|ConvertTo-Json -Depth 30 -Compress) -ne $document -or $ending.windows_gpu_generation -ne $gpu -or (Property-Values $ending) -ne $values){throw 'Opening the native choice changed the semantic selection or document/GPU ownership'}
  $closedRecords=[ordered]@{before_capture=$closed;after_capture=$afterCapture;after_popup=$afterPopup}
  $closedCaptions=@(foreach($state in $closedRecords.Keys){
   $record=$closedRecords[$state];$visible=@($record.texts|Where-Object {!$_.offscreen});$captionCurrent=$null
   if($record.expanded -ne 'Collapsed'){$issues+="$name $state did not retain a collapsed native combo"}
   if($visible.Count){
    $captionCurrent=@($visible|Where-Object {$_.name -ne $expected -or !$_.visible_in_combo}).Count -eq 0
    if(!$captionCurrent){$issues+="$name $state visible caption is stale or outside the arranged combo"}
   }
   [pscustomobject]@{state=$state;observable=($visible.Count -gt 0);caption_current=$captionCurrent;visual_review='required'}
  })
  $closedObservable=@($closedCaptions|Where-Object {!$_.observable}).Count -eq 0
  $closedCurrent=if(@($closedCaptions|Where-Object {$_.observable -and !$_.caption_current}).Count){$false}elseif($closedObservable){$true}else{$null}
  $entry=[pscustomobject]@{ordinal=$ordinal;tag=$choice.tag;expected=$expected;raw_index=$field.value.value;shared_field=$field;combo_id_expected=$comboId;option_id_expected=$optionId;collapsed=$closed;collapsed_after_capture=$afterCapture;popup=$opened;popup_selected_index=$popup.index;popup_selected_texts=$selectedTexts;after_popup=$afterPopup;collapsed_caption_states=$closedCaptions;collapsed_text_observable=$closedObservable;collapsed_caption_current=$closedCurrent;visual_review='required';document_unchanged=$true;gpu_generation=$gpu}
  $records+=$entry
  foreach($record in @($closed,$afterCapture,$opened,$afterPopup)){
   if($record.combo_id -ne $comboId -or $record.selected_id -ne $optionId){$issues+="$name replaced a retained ComboBox/ComboBoxItem"}
   if($record.selected_name -ne $expected){$issues+="$name selected-option accessibility caption is stale in $($record.expanded) state"}
  }
  if($popup.index -ne $rawIndex){$issues+="$name changed the native selected option index"}
  if(($closed.texts|ConvertTo-Json -Depth 6 -Compress) -ne ($afterCapture.texts|ConvertTo-Json -Depth 6 -Compress)){$issues+="$name collapsed caption changed during screenshot capture"}
  $visibleSelected=@($selectedTexts|Where-Object {!$_.offscreen})
  if(!$visibleSelected.Count -or @($visibleSelected|Where-Object {$_.name -ne $expected -or !$_.arranged -or !$_.contained_in_selected}).Count){$issues+="$name selected popup captions must all be current, arranged and contained in the selected item"}
  @{theme=$Theme;checks=$records;issues=$issues;visual_review='Required: compare raw collapsed/popup/after-popup screenshots; accessibility providers can differ from rendered selected content'}|ConvertTo-Json -Depth 30|Set-Content (Join-Path $run 'retained-blend-caption.json')
 }
 if($issues.Count){throw ('Retained blend caption proof failed: '+($issues -join '; '))}
}


function Shown-Value($Control){$name=$Control.Current.Name;$name.Substring($name.LastIndexOf(" ")+1)}
function Layers-Footer([switch]$Prepare){
 $view=Fresh-Model;$group=@($view.layout.groups|Where-Object active -eq 'layers')[0]
 if(!$group){throw 'Layers footer requires its active docked panel'}
 $minimum=($view.state.layer_tools.footer|Measure-Object min_width -Maximum).Maximum
 $edges=@($group.bounds.x,($group.bounds.x+$group.bounds.width))
 $distance={param($d)($edges|ForEach-Object {[Math]::Abs($d.bounds.x+$d.bounds.width*.5-$_)}|Measure-Object -Minimum).Minimum}
 $divider=@($view.layout.dividers|Where-Object {$_.axis -eq 'horizontal' -and !$_.fixed}|Sort-Object {& $distance $_})[0]
 if(!$divider -or (& $distance $divider) -gt 8){throw 'Layers has no column resize divider'}
 if($Prepare){
  $bounds=(Control ('divider-'+$divider.id) -Arranged).Current.BoundingRectangle
  $x=[int]($bounds.X+$bounds.Width/2);$y=[int]($bounds.Y+$bounds.Height/2)
  $direction=if([Math]::Abs($divider.bounds.x-$edges[0]) -lt [Math]::Abs($divider.bounds.x-$edges[1])){-1}else{1}
  $delta=[int][Math]::Ceiling(([Math]::Max(0,$minimum-$group.bounds.width)+2*$divider.bounds.width)*[CapyRowPointer]::GetDpiForWindow([IntPtr]$script:current.hwnd)/96.)
  [CapyRowPointer]::Initialize([uint32]$review.Id)
  try{[CapyRowPointer]::Down('mouse',$x,$y);[CapyRowPointer]::Move($x+$direction*$delta,$y)}finally{try{[CapyRowPointer]::Up()}finally{[CapyRowPointer]::Dispose()}}
 }
 $measurement=@{minimum_width=$minimum;width=$null;band_extent=$null}
 try{Wait-Until {$view=Model;$measurement.width=@($view.layout.groups|Where-Object id -eq $group.id)[0].bounds.width;$measurement.band_extent=@($view.state.workspace.layout.bands|Where-Object id -eq $divider.id)[0].extent;$measurement.width -ge $minimum -and (!$Prepare -or $measurement.band_extent -gt 0)} 'Layers did not expose its complete footer'}catch{
  if($_.Exception.Message -ne 'Layers did not expose its complete footer'){throw}
  throw ('Layers did not expose its complete footer: '+($measurement|ConvertTo-Json -Compress))
 }
 Control 'layer-new-selection' -Arranged|Out-Null
}
function Workspace-Grips{
 $nodes=@($root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)|Where-Object {$_.Current.AutomationId -match '^(group-grip-|panel-footer-grip-|ribbon-grip-|divider-|floating-\d+-)'})
 $ids=@($nodes|ForEach-Object {$_.Current.AutomationId}|Select-Object -Unique)
 if(!@($ids|Where-Object {$_ -like 'group-grip-*'}).Count -or !@($ids|Where-Object {$_ -like 'divider-*' -or $_ -like 'floating-*'}).Count){throw 'Private workspace did not expose actual group and resize handles for retained-copy acceptance'}
 $script:gripIdentities=Native-Identities $ids
 @($ids)|ConvertTo-Json|Set-Content (Join-Path $run 'workspace-grip-inventory.json')
}
function Check-WorkspaceGrips($View,[string]$Tag){
 Check-Identities $script:gripIdentities
 foreach($id in $script:gripIdentities.Keys){
  $control=Control $id
  if($id -like 'group-grip-*'){
   $caption=Catalog-Text $Tag 'documents-delivery-move-group' 'documents'
   if($control.Current.HelpText -ne (Catalog-Text $Tag 'documents-delivery-drag-panel' 'documents')){throw 'Retained group handle help stayed in an earlier language'}
  }elseif($id -like 'panel-footer-grip-*' -or $id -like 'ribbon-grip-*'){
   $panelId=$id -replace '^(panel-footer-grip-|ribbon-grip-)','';$panel=@($View.panels|Where-Object id -eq $panelId)
   if($panel.Count -ne 1){throw 'Retained panel handle lost its semantic owner'}
   $caption=(Catalog-Text $Tag 'native-move-panel' 'common').Replace('{ $title }',$panel[0].title)
  }else{$caption=Catalog-Text $Tag 'documents-delivery-resize-dock' 'documents'}
  if($control.Current.Name -ne $caption){throw "Retained workspace handle caption stayed stale: $id"}
 }
}
function Numeric-Tooltip{
 Capy-Tooltips $review.Id|Select-Object -First 1
}
function Preference-Numeric{
 Use-Window $first
 if(Find 'settings-button' -Visible){Invoke 'settings-button'}else{Menu-Command 'edit' 'settings'}
 Invoke-Id 'preference-page-input'
 $entry=Reveal 'setting-number-pan_speed';$identity=$entry.GetRuntimeId() -join ':'
 $pan=(Read-Snapshot (Settings-File)).pan_speed
 $baseline=Fresh-Model;$document=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$baseline.windows_gpu_generation
 Select-Draft $entry $numericDraft;Key 13;Select-Draft $entry $numericDraft
 Surface-Languages 'retained-numeric-validation' {
  $view=Fresh-Model $first $choice.tag;$control=Reveal 'setting-number-pan_speed'
  if(($control.GetRuntimeId() -join ':') -ne $identity -or !$control.Current.HasKeyboardFocus -or (Value $control) -ne $numericDraft -or (Selection $control) -ne $numericDraft -or ($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu -or (Read-Snapshot (Settings-File)).pan_speed -ne $pan){throw 'Native invalid numeric draft changed its editor, selected literal, focus, setting or document/GPU ownership'}
  if($control.Current.HelpText -ne (Catalog-Text $choice.tag 'numeric-invalid-expression' 'common')){throw 'Retained typed numeric error accessibility help stayed in an earlier language'}
  $title=Control 'number-caption-setting-number-pan_speed' -Arranged
  $away=$title.Current.BoundingRectangle;[CapyRowPointer]::Hover([int]($away.Left+$away.Width/2),[int]($away.Top+$away.Height/2))
  Wait-Until {$tip=Numeric-Tooltip;$tip -and $tip.Current.Name -eq $title.Current.Name} 'Native numeric title tooltip did not acknowledge hover' 10
  $bounds=$control.Current.BoundingRectangle;[CapyRowPointer]::Hover([int]($bounds.Left+$bounds.Width/2),[int]($bounds.Top+$bounds.Height/2))
  try{
   Wait-Until {$tip=Numeric-Tooltip;$tip -and $tip.Current.Name -eq (Catalog-Text $choice.tag 'numeric-invalid-expression' 'common')} 'Retained native error tooltip did not use the current canonical copy' 10
  }catch{
   if($_.Exception.Message -cne 'Retained native error tooltip did not use the current canonical copy'){throw}
   $failure=$_
   $context=[ordered]@{tag=$choice.tag;expected=$null;help_text=$null;tooltips=$null;cursor=$null;field_bounds=$null;hover_away_bounds=@{x=$away.X;y=$away.Y;width=$away.Width;height=$away.Height};hover_field_bounds=@{x=$bounds.X;y=$bounds.Y;width=$bounds.Width;height=$bounds.Height}}
   try{$point=[CapyRowPointer+Point]::new();if(![CapyRowPointer]::GetCursorPos([ref]$point)){throw 'GetCursorPos returned no position'};$context.cursor=@{x=$point.x;y=$point.y}}catch{$context.cursor='Read failed: '+$_.Exception.Message}
   try{
    $rect=$control.GetCurrentPropertyValue([System.Windows.Automation.AutomationElement]::BoundingRectangleProperty)
    $context.field_bounds=if($null-eq$rect-or$rect.IsEmpty-or$rect.Width-le0-or$rect.Height-le0){'Unavailable: field rectangle missing or empty'}else{@{x=$rect.X;y=$rect.Y;width=$rect.Width;height=$rect.Height}}
   }catch{$context.field_bounds='Read failed: '+$_.Exception.Message}
   try{$context.expected=Catalog-Text $choice.tag 'numeric-invalid-expression' 'common'}catch{$context.expected='Read failed: '+$_.Exception.Message}
   try{$context.help_text=$control.GetCurrentPropertyValue([System.Windows.Automation.AutomationElement]::HelpTextProperty)}catch{$context.help_text='Read failed: '+$_.Exception.Message}
   try{$context.tooltips=@(Capy-Tooltips $review.Id|ForEach-Object {[ordered]@{Name=$_.GetCurrentPropertyValue([System.Windows.Automation.AutomationElement]::NameProperty);AutomationId=$_.GetCurrentPropertyValue([System.Windows.Automation.AutomationElement]::AutomationIdProperty)}})}catch{$context.tooltips='Read failed: '+$_.Exception.Message}
   $details=if($failure.ErrorDetails){$failure.ErrorDetails.Message}else{$failure.Exception.Message}
   $failure.ErrorDetails=[Management.Automation.ErrorDetails]::new($details+"`n"+($context|ConvertTo-Json -Depth 4 -Compress))
   throw $failure
  }
 }
 Use-Window $first;$entry=Control 'setting-number-pan_speed';$entry.SetFocus();Key 27
 Invoke 'CloseButton';Wait-Until {$view=Model;$view -and !$view.preferences} 'Numeric Preferences did not close' 15
 Use-Window $textWindow
}

function Property-Panel([string]$Id){
 $view=Fresh-Model
 if(@($view.layout.groups|Where-Object active -eq $Id).Count -eq 0){Invoke-Id $(if(Find ('drawer-tab-'+$Id)){'drawer-tab-'+$Id}else{'panel-tab-'+$Id})}
 Wait-Until {$view=Model;$view -and @($view.layout.groups|Where-Object active -eq $Id).Count} "Native panel did not become active: $Id" 20
}
function Copy-Panel([string]$Id,[string]$Probe){
 $menu={param($Panel)
  $window=@((Fresh-Model).application_menus|Where-Object id -eq 'window')[0]
  $items=@($window.model.sections|ForEach-Object {$_}|Where-Object {$_.action.type -eq 'customize' -and $_.action.action.type -eq 'set_panel_visible' -and $_.action.action.panel -eq $Panel})
  if($items.Count -ne 1 -or !$items[0].enabled){throw "Shared Window menu has no single enabled panel action: $Panel"};$items[0]
 }
 $item=& $menu $Id
 if(!$item.selected){
  Application-Menu 'window'
  (Control $item.label -Name -Type ([System.Windows.Automation.ControlType]::MenuItem)).GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
  Wait-Until {(& $menu $Id).selected} "Window menu did not show panel: $Id" 20
 }
 if(@((Fresh-Model).layout.collapsed|Where-Object {$_.groups.icons.panel -contains $Id}).Count){
  $icon=Control ('column-icon-'+$Id) -Arranged;$icon.SetFocus();Wait-Until {$icon.Current.HasKeyboardFocus} 'Collapsed column icon did not receive focus';[CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x10),0x79)
  Invoke (Catalog-Text (Fresh-Model).windows_active_tag 'workspace-expand-column-menu' 'workspace') -Name
  Wait-Until {@((Model).layout.collapsed|Where-Object {$_.groups.icons.panel -contains $Id}).Count -eq 0} "Native column did not expand for panel: $Id" 20
 }
 Wait-Until {@((Model).layout.groups|Where-Object {$_.panels -contains $Id}).Count -eq 1} "Shown panel has no single native workspace group: $Id" 20
 Property-Panel $Id
 $null=Control $Probe -Arranged
}
function Panel-CopySurfaces{
 Use-Window $first;Copy-Panel 'navigator' 'navigator-overview'
 $overview=Control 'navigator-overview' -Arranged
 $navigator=$null;$captions=@($shippedTags|ForEach-Object {Catalog-Text $_ 'commands-show-navigator' 'commands'})
 for($parent=[System.Windows.Automation.TreeWalker]::RawViewWalker.GetParent($overview);$parent -and $parent.Current.ProcessId -eq $review.Id;$parent=[System.Windows.Automation.TreeWalker]::RawViewWalker.GetParent($parent)){
  if($parent.Current.ControlType -eq [System.Windows.Automation.ControlType]::Group -and $captions -contains $parent.Current.Name){$navigator=$parent;break}
 }
 if(!$navigator){throw 'Native Navigator has no source-named Grid peer in its actual raw ancestry'}
 $navigatorIdentity=$navigator.GetRuntimeId() -join ':'
 $navigation=@('zoom_out','zoom_in','rotate_left','rotate_right','flip_horizontal','flip_vertical')
 $identities=Native-Identities (@('navigator-overview')+@($navigation|ForEach-Object {'navigator-'+$_}))
 $baseline=Fresh-Model;$document=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$baseline.windows_gpu_generation
 Surface-Languages 'retained-navigator-copy' {
  $view=Fresh-Model $first $choice.tag
  if($navigator.Current.Name -ne (Catalog-Text $choice.tag 'commands-show-navigator' 'commands') -or (Control 'navigator-overview').Current.Name -ne (Catalog-Text $choice.tag 'native-color-navigator-overview' 'common')){throw 'Retained Navigator container or overview caption stayed stale'}
  foreach($id in $navigation){$command=@($view.state.commands|Where-Object id -eq $id)[0];$control=Control ('navigator-'+$id);if(!$command -or $control.Current.Name -ne $command.label -or $control.Current.HelpText -ne $command.tooltip){throw "Retained Navigator command copy stayed stale: $id"}}
  Check-Identities $identities
  if(($navigator.GetRuntimeId() -join ':') -ne $navigatorIdentity -or ($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu){throw 'Navigator publication replaced its container or changed document/GPU ownership'}
 }
 Copy-Panel 'palettes' 'palettes-panel'
 $normal=@('palettes-panel','palette-history','palette-swatches','palette-selector','palette-name','palette-detail','palette-add','palette-history-expand')
 $identities=Native-Identities $normal
 $baseline=Fresh-Model;$document=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$baseline.windows_gpu_generation
 if(!$baseline.palette_panel.can_name){throw 'Palette caption fixture requires an editable current paint color'}
 $palette=$baseline.state.color_library|ConvertTo-Json -Depth 80 -Compress
 Surface-Languages 'retained-palettes-copy' {
  $view=Fresh-Model $first $choice.tag
  $captions=@{'palettes-panel'=@('workspace-panel-palettes','workspace');'palette-history'=@('native-palettes-recent','common');'palette-swatches'=@('native-palettes-saved','common');'palette-selector'=@('native-palettes-choose','common');'palette-add'=@('native-palettes-add-current','common');'palette-history-expand'=@('native-palettes-expand-history','common')}
  foreach($id in $captions.Keys){$copy=$captions[$id];if((Control $id).Current.Name -ne (Catalog-Text $choice.tag $copy[0] $copy[1])){throw "Retained Palette caption stayed stale: $id"}}
  foreach($pair in @(@('palette-history','native-palettes-history-help'),@('palette-detail','native-palettes-hex-help'),@('palette-add','native-palettes-add-current'),@('palette-history-expand','native-palettes-expand-history'))){if((Control $pair[0]).Current.HelpText -ne (Catalog-Text $choice.tag $pair[1] 'common')){throw "Retained Palette help stayed stale: $($pair[0])"}}
  $selector=(Catalog-Text $choice.tag 'native-choose-palette' 'common').Replace('{ $name }',$view.palette_panel.name)
  if((Control 'palette-selector').Current.HelpText -ne $selector){throw 'Retained Palette selector help stayed stale'}
  Check-Identities $identities
  if(($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu -or ($view.state.color_library|ConvertTo-Json -Depth 80 -Compress) -ne $palette){throw 'Palette publication changed authored colors or document/GPU ownership'}
 }
 Invoke-Id 'palette-selector';$search=Control 'palette-search' -Arranged;Select-Draft $search $literalName
 $emptyCaption=Catalog-Text (Fresh-Model).windows_active_tag 'native-palettes-no-matches' 'common'
 Wait-Until {(Find 'palette-search' -Visible).Current.HasKeyboardFocus -and (Find $emptyCaption -Name -Within (Control 'palettes-panel') -Type ([System.Windows.Automation.ControlType]::Text) -Visible) -and @((Control 'palette-list').FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Button))).Count -eq 0} 'Private Palette query did not acknowledge its native empty result state' 15
 $selection=Selection $search;$identities=Native-Identities @('palettes-panel','palette-search','palette-list','palette-library-add')
 Surface-Languages 'retained-palette-query-copy' {
  $view=Fresh-Model $first $choice.tag;$entry=Control 'palette-search';$caption=Catalog-Text $choice.tag 'native-palettes-find' 'common'
  if($entry.Current.Name -ne $caption -or (Control 'palette-list').Current.Name -ne (Catalog-Text $choice.tag 'workspace-panel-palettes' 'workspace')){throw 'Retained Palette chooser caption stayed stale'}
  $add=Control 'palette-library-add';$expected=Catalog-Text $choice.tag 'native-palettes-new-import' 'common'
  if($add.Current.Name -ne $expected -or $add.Current.HelpText -ne $expected){throw 'Retained Palette new/import caption or help stayed stale'}
  Check-VisibleText 'palettes-panel' (Catalog-Text $choice.tag 'native-palettes-no-matches' 'common')
  Check-Identities $identities
  if((Value $entry) -ne $literalName -or (Selection $entry) -ne $selection -or !$entry.Current.HasKeyboardFocus -or ($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu -or ($view.state.color_library|ConvertTo-Json -Depth 80 -Compress) -ne $palette){throw 'Palette chooser publication changed its exact native query/selection/focus, authored colors or document/GPU ownership'}
 }
 $search.SetFocus();Key 27;Wait-Until {!(Find 'palette-search' -Visible)} 'Palette chooser did not close with Escape'
 Invoke-Id 'palette-name';$editor=Control 'palette-name-editor' -Arranged;$editorIdentity=$editor.GetRuntimeId() -join ':';$editor.SetFocus();Key 27
 Wait-Until {!(Find 'palette-name-editor' -Visible)} 'Palette name editor did not cancel before language publication'
 Surface-Languages 'retained-palette-editor-copy' {
  Invoke-Id 'palette-name';$entry=Control 'palette-name-editor' -Arranged
  if($entry.Current.Name -ne (Catalog-Text $choice.tag 'native-palettes-name' 'common') -or ($entry.GetRuntimeId() -join ':') -ne $editorIdentity){throw 'Retained Palette name editor caption stayed stale or its native identity changed'}
  $entry.SetFocus();Key 27;Wait-Until {!(Find 'palette-name-editor' -Visible)} 'Palette name editor did not cancel after caption acceptance'
  $view=Fresh-Model $first $choice.tag
  if(($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu -or ($view.state.color_library|ConvertTo-Json -Depth 80 -Compress) -ne $palette){throw 'Palette caption-only edit/cancel changed authored colors or document/GPU ownership'}
 }
 Stats-CopySurface
}
function Stats-CopySurface{
 Use-Window $first;Copy-Panel 'stats' 'renderer-stat-0';$record=Reveal-PanelControl 'stats' 'stroke-recording';$recordIdentity=$record.GetRuntimeId() -join ':'
 $idleHelp=@($shippedTags|ForEach-Object {Catalog-Text $_ 'native-color-record-tablet' 'common'})
 if($idleHelp -notcontains $record.Current.HelpText){throw 'Diagnostics copy fixture requires the ordinary idle recording control'}
 $baseline=Fresh-Model;$document=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$baseline.windows_gpu_generation
 Surface-Languages 'retained-diagnostics-record-help' {
  $record=Reveal-PanelControl 'stats' 'stroke-recording';$view=Fresh-Model $first $choice.tag
  if($record.Current.HelpText -ne (Catalog-Text $choice.tag 'native-color-record-tablet' 'common') -or ($record.GetRuntimeId() -join ':') -ne $recordIdentity){throw 'Retained idle Diagnostics record help stayed stale or the control was replaced'}
  if(($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu){throw 'Diagnostics copy publication changed document/GPU ownership'}
 }
}

function Filter-Options{
 $box=Control 'filter-category';$pattern=$box.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern);$pattern.Expand()
 $hit=@{items=@()};$count=@((Fresh-Model).state.filter_categories).Count
 Wait-Until {$hit.items=@($box.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::ListItem)));$hit.items.Count -eq $count} 'Filter category native option inventory did not match the shared categories' 15
 $pattern.Collapse();$hit.items
}
function Filter-Owner($View){
 if(($View.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $filterDocument -or $View.windows_gpu_generation -ne $filterGpu -or ($View.state.filter_picker.category|ConvertTo-Json -Compress) -ne $filterCategory -or $View.state.filter_picker.selected -ne $filterSelected){throw 'Filter locale publication changed category, selected filter, document history or GPU ownership'}
}
function Filter-Surfaces{
 Use-Window $first;Property-Panel 'adjustments'
 if($null -ne (Fresh-Model).state.filter_picker.search){Invoke-Id 'filter-search-toggle';Wait-Until {$view=Model;$view -and $null -eq $view.state.filter_picker.search} 'Filter search did not close before the retained inventory proof' 15}
 $baseline=Fresh-Model
 if($null -ne $baseline.state.filter_picker.category -or !@($baseline.state.adjustments).Count){throw 'Filter retention requires the real All category and populated shared results'}
 $filterDocument=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$filterGpu=$baseline.windows_gpu_generation
 $filterCategory=$baseline.state.filter_picker.category|ConvertTo-Json -Compress;$filterSelected=$baseline.state.filter_picker.selected
 $filterInventory=@($baseline.state.adjustments|ForEach-Object {Select-Object -InputObject $_ -Property id,category,icon,category_icon,animated,action})|ConvertTo-Json -Depth 12 -Compress
 $ids=@('filter-picker','filter-category','filter-search-toggle','filter-list')+@($baseline.state.adjustments|ForEach-Object {'filter-'+$_.id})
 $identities=Native-Identities $ids;$optionIds=@(Filter-Options|ForEach-Object {$_.GetRuntimeId() -join ':'})
 $selectedIdentity=(Selected-Option (Control 'filter-category')).GetRuntimeId() -join ':'
 $bundled=@($baseline.state.adjustments|Where-Object bundled_preview);if(!$bundled.Count){throw 'Filter copy fixture requires actual bundled previews'}
 $previewIdentities=@{};$ready=@($shippedTags|ForEach-Object {Catalog-Text $_ 'native-header-ready' 'common'});$filterList=Control 'filter-list' -Arranged
 foreach($result in $bundled){$image=Control ('filter-preview-'+$result.id) -Within $filterList;Wait-Until {$ready -contains $image.Current.ItemStatus} "Bundled preview never became actually ready: $($result.id)" 20;$previewIdentities[$result.id]=$image.GetRuntimeId() -join ':'}
 Surface-Languages 'retained-filter-results' {
  $view=Fresh-Model $first $choice.tag;Filter-Owner $view;Check-Identities $identities
  foreach($id in @('filter-picker','filter-list')){if((Control $id).Current.Name -ne (Catalog-Text $choice.tag 'workspace-panel-adjustments' 'workspace')){throw "Retained filter container accessibility title stayed stale: $id"}}
  $inventory=@($view.state.adjustments|ForEach-Object {Select-Object -InputObject $_ -Property id,category,icon,category_icon,animated,action})|ConvertTo-Json -Depth 12 -Compress
  if($null -ne $view.state.filter_picker.search -or $inventory -ne $filterInventory -or ((Selected-Option (Control 'filter-category')).GetRuntimeId() -join ':') -ne $selectedIdentity){throw 'Filter result inventory or selected category native identity changed during locale publication'}
  $options=@(Filter-Options)
  foreach($i in 0..($options.Count-1)){if(($options[$i].GetRuntimeId() -join ':') -ne $optionIds[$i] -or $options[$i].Current.Name -ne $view.state.filter_categories[$i].label){throw 'Retained filter category option identity or caption stayed stale'}}
  if((Control 'filter-category').Current.Name -ne (Catalog-Text $choice.tag 'native-color-category' 'common') -or (Control 'filter-search-toggle').Current.Name -ne (Catalog-Text $choice.tag 'resources-search-filters' 'resources')){throw 'Filter category or search toggle retained an earlier language'}
  foreach($result in $view.state.adjustments){$row=Control ('filter-'+$result.id);$status=if($result.id -eq $filterSelected){Catalog-Text $choice.tag 'native-search-selected' 'common'}else{''};if($row.Current.Name -ne $result.label -or $row.Current.ItemStatus -ne $status){throw 'Filter result caption or selected accessibility status stayed stale'}}
  foreach($id in $previewIdentities.Keys){$result=@($view.state.adjustments|Where-Object id -eq $id)[0];$image=Control ('filter-preview-'+$id) -Within $filterList;if(!$result.bundled_preview -or ($image.GetRuntimeId() -join ':') -ne $previewIdentities[$id] -or $image.Current.Name -ne $result.label -or $image.Current.ItemStatus -ne (Catalog-Text $choice.tag 'native-header-ready' 'common')){throw "Retained ready bundled preview identity or current copy changed: $id"}}
  Check-VisibleText 'filter-category' $view.state.filter_categories[0].label
 }
 Invoke-Id 'filter-search-toggle';Wait-Until {$view=Model;$view -and $null -ne $view.state.filter_picker.search -and (Find 'filter-search' -Visible)} 'Filter search did not open its real native editor' 15
 $search=Control 'filter-search' -Arranged;Select-Draft $search $literalName
 Wait-Until {$view=Model;$view -and $view.state.filter_picker.search -eq $literalName -and @($view.state.adjustments).Count -eq 0 -and (Find 'filter-empty' -Visible)} 'Literal Unicode filter query did not acknowledge its empty result state' 15
 $identities=Native-Identities @('filter-picker','filter-search','filter-search-toggle','filter-list','filter-empty')
 Surface-Languages 'retained-filter-query' {
  $view=Fresh-Model $first $choice.tag;Filter-Owner $view;Check-Identities $identities;$entry=Control 'filter-search'
  foreach($id in @('filter-picker','filter-list')){if((Control $id).Current.Name -ne (Catalog-Text $choice.tag 'workspace-panel-adjustments' 'workspace')){throw "Retained filter query container accessibility title stayed stale: $id"}}
  if($view.state.filter_picker.search -ne $literalName -or @($view.state.adjustments).Count -ne 0 -or (Value $entry) -ne $literalName -or (Selection $entry) -ne $literalName -or !$entry.Current.HasKeyboardFocus){throw 'Filter search lost its literal Unicode query, native selection, restored keyboard focus or empty result state'}
  $caption=Catalog-Text $choice.tag 'resources-search-filters' 'resources'
  if($entry.Current.Name -ne $caption -or (Control 'filter-search-toggle').Current.Name -ne $caption){throw 'Retained filter query editor or toggle caption stayed stale'}
  Check-VisibleText 'filter-empty' (Catalog-Text $choice.tag 'resources-no-matching-filters' 'resources')
 }
 Invoke-Id 'filter-search-toggle';Wait-Until {$view=Model;$view -and $null -eq $view.state.filter_picker.search -and @($view.state.adjustments).Count -gt 0} 'Filter results did not return after cancelling literal search' 15
}
function Property-Filter([string]$Id){
 Property-Panel 'adjustments'
 if($null -ne (Fresh-Model).state.filter_picker.search){
  Invoke-Id 'filter-search-toggle'
  Wait-Until {$view=Model;$view -and $null -eq $view.state.filter_picker.search} 'Native filter search did not close before reading the complete inventory' 20
 }
 $view=Fresh-Model
 if($null -ne $view.state.filter_picker.category){throw 'Private Properties fixture requires the unchanged All filters category'}
 $filter=@($view.state.adjustments|Where-Object id -eq $Id)[0]
 if(!$filter){throw "Shared filter inventory is missing $Id"}
 Invoke-Id 'filter-search-toggle'
 (Control 'filter-search').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($filter.label)
 Wait-Until {$view=Model;$view -and $view.state.filter_picker.search -eq $filter.label -and (Find ('filter-'+$Id))} "Native filter search did not resolve $Id" 20
 Invoke-Id ('filter-'+$Id)
 Wait-Until {$view=Model;$view -and $view.state.layer_properties.description -eq $filter.label} "Inserted filter did not become active: $Id" 20
 Property-Panel 'properties'
}
function Property-Values($View){
 $View.state.layer_properties|Select-Object layer,page,@{Name='values';Expression={@($_.controls|Select-Object key,value)}}|ConvertTo-Json -Depth 40 -Compress
}
function Property-Owner($View){
 if(($View.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $propertyDocument -or $View.windows_gpu_generation -ne $propertyGpu -or (Property-Values $View) -ne $propertyValues){
  @{expected_document=$propertyDocument;actual_document=($View.state.document_file|ConvertTo-Json -Depth 20 -Compress);expected_gpu=$propertyGpu;actual_gpu=$View.windows_gpu_generation;expected_properties=$propertyValues;actual_properties=(Property-Values $View)}|ConvertTo-Json -Depth 40|Set-Content (Join-Path $run 'retained-properties-owner-failure.json')
  throw 'Locale publication changed retained effect values, page, document history or GPU ownership'
 }
}
function Property-Surfaces{
 Use-Window $first
 & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -WindowHandle $first.hwnd -Action Resize -Width 1550 -Height 1400 -StateDirectory $run
 Property-Filter 'color_balance'
 $view=Fresh-Model
 $midtones=@($view.state.layer_properties.pages|Where-Object id -eq 'midtones')[0]
 Choose-Option 'properties-page' $midtones.label
 Wait-Until {$view=Model;$view -and $view.state.layer_properties.page -eq 'midtones' -and (Find 'property-midtones_red')} 'Properties page did not select its semantic midtones page' 20
 $entry=Control 'property-midtones_red';Select-Draft $entry $numericDraft
 $baseline=Fresh-Model;$propertyDocument=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$propertyGpu=$baseline.windows_gpu_generation;$propertyValues=Property-Values $baseline
 $identities=Native-Identities @('layer-properties','properties-page','property-midtones_red','property-preserve_luminance')
 $pageIdentity=(Selected-Option (Control 'properties-page')).GetRuntimeId() -join ':'
 Surface-Languages 'retained-properties-page-numeric-toggle' {
  $view=Fresh-Model $first $choice.tag;Property-Owner $view;Check-Identities $identities
  $page=@($view.state.layer_properties.pages|Where-Object id -eq 'midtones')[0]
  $number=@($view.state.layer_properties.controls|Where-Object key -eq 'midtones_red')[0];$toggle=@($view.state.layer_properties.controls|Where-Object key -eq 'preserve_luminance')[0]
  if((Selected-Option (Control 'properties-page')).Current.Name -ne $page.label -or ((Selected-Option (Control 'properties-page')).GetRuntimeId() -join ':') -ne $pageIdentity){throw 'Properties page option lost its identity or current caption'}
  Check-VisibleText 'properties-page' $page.label
  $current=Control 'property-midtones_red'
  if((Value $current) -ne $numericDraft -or (Selection $current) -ne $numericDraft -or $current.Current.Name -ne (Catalog-Text $choice.tag 'numeric-edit-label' 'common').Replace('{ $label }',$number.label)){throw 'Properties numeric editor lost its Unicode draft, selected literal or current caption'}
  $expectedToggle=if($toggle.value.value){[System.Windows.Automation.ToggleState]::On}else{[System.Windows.Automation.ToggleState]::Off}
  if((Control 'property-preserve_luminance').Current.Name -ne $toggle.label -or (Control 'property-preserve_luminance').GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -ne $expectedToggle){throw 'Properties toggle lost its raw state or current caption'}
 }
 (Control 'property-midtones_red').SetFocus();Key 27
 Property-Filter 'curves'
 $graph=Control 'property-rgb-curve' -Arranged;$bounds=$graph.Current.BoundingRectangle
 [CapyRowPointer]::Down('mouse',[int]($bounds.Left+$bounds.Width*.5),[int]($bounds.Top+$bounds.Width*.25));[CapyRowPointer]::Up()
 (Fresh-Model)|ConvertTo-Json -Depth 80|Set-Content (Join-Path $run 'curve-contact-before-settlement-model.json')
 Wait-Until {$view=Model;$view -and @($view.state.layer_properties.controls|Where-Object key -eq 'rgb')[0].curve.selected -eq 1 -and @($view.state.layer_properties.controls|Where-Object key -eq 'rgb')[0].value.value.Count -eq 3 -and @($view.state.commands|Where-Object id -eq 'undo')[0].enabled} 'Native curve release did not commit and select its interior precise point' 20
 Select-Draft (Control 'property-rgb-output') $numericDraft
 $baseline=Fresh-Model;$propertyDocument=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$propertyGpu=$baseline.windows_gpu_generation;$propertyValues=Property-Values $baseline
 $baseline|ConvertTo-Json -Depth 80|Set-Content (Join-Path $run 'curve-before-locale-model.json')
 $choiceValue=$baseline.state.layer_properties.page
 $choicePage=@($baseline.state.layer_properties.pages|Where-Object id -eq $choiceValue)[0]
 if(!$choicePage -or $choiceValue -ne 'rgb'){throw 'Curves fixture did not expose its actual RGB channel page choice'}
 $choiceId='properties-page'
 $identities=Native-Identities @('layer-properties',$choiceId,'property-rgb-curve','property-rgb-input','property-rgb-output')
 $curveBefore=@($baseline.state.layer_properties.controls|Where-Object key -eq 'rgb')[0].curve
 $optionIdentity=(Selected-Option (Control $choiceId)).GetRuntimeId() -join ':'
 Surface-Languages 'retained-properties-choice-curve-coordinate' {
  $view=Fresh-Model $first $choice.tag;Property-Owner $view;Check-Identities $identities
  $page=@($view.state.layer_properties.pages|Where-Object id -eq $choiceValue)[0];$expected=$page.label
  if(!$page -or $view.state.layer_properties.page -ne $choiceValue -or (Control $choiceId).Current.Name -ne $view.state.layer_properties.title -or (Selected-Option (Control $choiceId)).Current.Name -ne $expected -or ((Selected-Option (Control $choiceId)).GetRuntimeId() -join ':') -ne $optionIdentity){throw 'Properties choice lost its current label or retained semantic option'}
  Scroll-Position (Control $choiceId) 0
  Check-VisibleText $choiceId $expected
  $curve=@($view.state.layer_properties.controls|Where-Object key -eq 'rgb')[0].curve;$output=Control 'property-rgb-output'
  if($curve.epoch -ne $curveBefore.epoch -or $curve.selected -ne $curveBefore.selected -or $curve.input.value -ne $curveBefore.input.value -or $curve.output.value -ne $curveBefore.output.value -or (Value $output) -ne $numericDraft -or (Selection $output) -ne $numericDraft){throw 'Precise curve coordinate lost its raw point, owner epoch, pending Unicode draft or selected literal'}
  if($output.Current.Name -ne (Catalog-Text $choice.tag 'numeric-edit-label' 'common').Replace('{ $label }',$curve.axes[1].label) -or (Control 'property-rgb-curve').Current.HelpText -ne $curve.help){throw 'Precise curve field or graph help did not follow current shared captions'}
 }
 (Control 'property-rgb-output').SetFocus();Key 27
 foreach($surface in @(@{filter='split_tone';key='shadows'},@{filter='gradient_map';key='gradient'})){
  Property-Filter $surface.filter;$colorId='property-'+$surface.key+'-color'
  Invoke-Id $colorId
  Wait-Until {(Find 'edit-color-0-0')} 'Edit Color did not open' 20
  Invoke-Id 'edit-color-0-0';$colorEntry=Control 'edit-color-0-0-entry';Select-Draft $colorEntry $numericDraft;Key 13
  $baseline=Fresh-Model;$propertyDocument=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$propertyGpu=$baseline.windows_gpu_generation;$propertyValues=Property-Values $baseline
  $colorIds=@($colorId,'edit-color-form-0','edit-color-apply','edit-color-error','edit-color-0-0-entry','edit-color-0-1','edit-color-0-2')
  if($surface.key -eq 'gradient'){$colorIds+=@('property-gradient-gradient','property-gradient-position','property-gradient-interpolation','property-gradient-reverse','property-gradient-remove','property-gradient-reset','property-gradient-use-color')}
  $identities=Native-Identities $colorIds
  $otherValues=@(1..2|ForEach-Object {Shown-Value (Control ('edit-color-0-'+$_))})
  Surface-Languages ('retained-color-form-'+$surface.filter) {
   $view=Fresh-Model $first $choice.tag;Property-Owner $view;Check-Identities $identities
   $current=Control 'edit-color-0-0-entry'
   if((Value $current) -ne $numericDraft){throw 'Edit Color lost its native field or Unicode draft'}
   foreach($i in 1..2){if((Shown-Value (Control ('edit-color-0-'+$i))) -ne $otherValues[$i-1]){throw 'Edit Color changed another retained value'}}
   if($current.Current.Name -ne (Catalog-Text $choice.tag 'settings-red' 'settings')){throw 'The open color value retained an earlier language caption'}
   foreach($i in 1..2){$field=@('red','green','blue')[$i];if(!(Control ('edit-color-0-'+$i)).Current.Name.StartsWith((Catalog-Text $choice.tag ('settings-'+$field) 'settings'))){throw 'Color value retained an earlier language caption'}}
   if((Control 'edit-color-form-0').Current.Name -ne 'RGB' -or (Control 'edit-color-apply').Current.IsEnabled){throw 'Edit Color lost its format or enabled a refused draft'}
   if((Control 'edit-color-error').Current.Name -ne (Catalog-Text $choice.tag 'color-form-finite-field').Replace('{ $label }',(Catalog-Text $choice.tag 'settings-red' 'settings'))){throw 'Edit Color refusal did not follow the current language'}
  }
  Invoke-Id 'edit-color-cancel';Wait-Until {!(Find 'edit-color-apply')} 'Cancel did not close Edit Color'
 }
 Menu-Command 'file' 'new_document'
 New-DrawingPixels 64 64
 $floatDepth=@((Fresh-Model).state.new_drawing.depths|Where-Object value -eq 'F16')[0]
 if(!$floatDepth){throw 'Shared creation inventory has no F16 semantic depth'}
 Choose-Option 'document-depth' $floatDepth.label;Invoke 'new-drawing-create'
 Wait-Until {$view=Model;$view -and $view.color_panel.hdr -and $view.color_panel.document_depth -eq 'F16' -and $view.state.tabs[-1].width -eq 64} 'Floating test document did not prepare its HDR color controls' 45
 Property-Filter 'gradient_map';$colorId='property-gradient-color';Invoke-Id $colorId
 Wait-Until {(Find 'edit-color-intensity')} 'Floating document Edit Color did not expose intensity' 20
 Invoke-Id 'edit-color-intensity';Select-Draft (Control 'edit-color-intensity-entry') '12+';Key 13
 $baseline=Fresh-Model;$propertyDocument=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$propertyGpu=$baseline.windows_gpu_generation;$propertyValues=Property-Values $baseline
 $identities=Native-Identities @($colorId,'edit-color-form-0','edit-color-intensity-entry','edit-color-apply','edit-color-error')
 Surface-Languages 'retained-hdr-color-intensity-error' {
  $view=Fresh-Model $first $choice.tag;Property-Owner $view;Check-Identities $identities
  $intensity=Control 'edit-color-intensity-entry'
  if(!$view.color_panel.hdr -or $view.color_panel.document_depth -ne 'F16' -or (Value $intensity) -ne '12+' -or (Selection $intensity) -ne '12+' -or (Control 'edit-color-apply').Current.IsEnabled){throw 'Floating Edit Color lost its invalid EV draft, selection or refusal eligibility'}
  if($intensity.Current.Name -ne (Catalog-Text $choice.tag 'native-color-intensity-ev' 'common') -or (Control 'edit-color-error').Current.Name -ne (Catalog-Text $choice.tag 'color-form-finite-field').Replace('{ $label }',(Catalog-Text $choice.tag 'native-color-intensity-ev' 'common'))){throw 'Floating Edit Color EV syntax refusal did not use current canonical copy'}
 }
 Select-Draft (Control 'edit-color-intensity-entry') '1.25';Key 13
 Wait-Until {!(Find 'edit-color-intensity-entry')} 'Floating Edit Color did not accept the corrected EV'
 $identities=Native-Identities @($colorId,'edit-color-form-0','edit-color-intensity','edit-color-apply')
 Surface-Languages 'retained-hdr-color-intensity-retry' {
  $view=Fresh-Model $first $choice.tag;Property-Owner $view;Check-Identities $identities
  $intensity=Control 'edit-color-intensity'
  if(!(Control 'edit-color-apply').Current.IsEnabled -or !$intensity.Current.Name.EndsWith('+1.25 EV')){throw 'Floating Edit Color retry did not accept the corrected EV'}
  if(!$intensity.Current.Name.StartsWith((Catalog-Text $choice.tag 'native-color-intensity-ev' 'common')) -or (Find 'edit-color-error' -Visible)){throw 'Floating Edit Color retry kept a stale refusal or caption'}
 }
 Invoke-Id 'edit-color-cancel';Wait-Until {!(Find 'edit-color-apply')} 'Cancel did not close Edit Color'
 Use-Window $textWindow
}

function Toolbar-GroupedLanguageSurface{
 $owners=@(Windows|Where-Object {(Model $_).windows_workspace.id -eq 'builtin:workspace:photographer'})
 if($owners.Count -gt 1){throw 'Photo workspace has more than one owned window'}
 $targetWindow=if($owners.Count){$owners[0]}else{$first}
 Use-Window $targetWindow
 $window=$root.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern)
 $window.SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Maximized)
 Wait-Until {$window.Current.WindowVisualState -eq [System.Windows.Automation.WindowVisualState]::Maximized} 'Grouped toolbar window did not maximize'
 $ast=[Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'exercise-toolbar-components.ps1'),[ref]$null,[ref]$null)
 $method=@($ast.FindAll({param($n)$n-is[Management.Automation.Language.FunctionDefinitionAst]-and$n.Name-eq'Switch-Workspace'},$true));if($method.Count-ne1){throw 'Expected original workspace selector'};Invoke-Expression $method[0].Extent.Text
 if((Model).windows_workspace.id -ne 'builtin:workspace:photographer'){Switch-Workspace 'Photo' 'builtin:workspace:photographer'}
 $pencil=@((Fresh-Model).state.commands|Where-Object id -eq 'pencil')
 if($pencil.Count-ne1-or!$pencil[0].enabled){throw 'Shared current Pencil command unavailable'}
 Search-Command $pencil[0].label 'pencil'
 Wait-Canvas {$v=Model;$v.state.brush.preset-eq2-and$v.brush_ready-and(@($v.state.tool_settings.id)-join',')-ceq'size,flow,grain_depth,material_hardness,smoothing_strength,angle,opacity'} 'Current Pencil did not prepare grouped options' 8
 $pencilSmoothing=@((Fresh-Model).state.tool_settings|Where-Object id -eq 'smoothing_strength')
 if($pencilSmoothing.Count-ne1-or$pencilSmoothing[0].group_id-or$pencilSmoothing[0].group){throw 'Current Pencil smoothing must have no section heading'}
 $options=@(foreach($panel in (Fresh-Model).panels){$panel.tiles|Where-Object {$_.control.kind-eq'tool_options'}})
 if($options.Count-ne1){throw 'Exactly one current ToolOptions component required'}
 $pencilTile=Control (Tool-Tile 'pencil') -Arranged
 if($pencilTile.Current.ProcessId-ne$review.Id){throw 'Current Pencil tile belongs to another process'}
 if((Fresh-Model).state.customization.drawer){Key 27;Wait-Until {$null-eq(Model).state.customization.drawer} 'Tool drawer did not dismiss before grouped toolbar setup' 8}
 foreach($setting in @(@{property='text';message='workspace-tool-options-icons';checked=[System.Windows.Automation.ToggleState]::Off},@{property='sliders';message='workspace-show-sliders-menu';checked=[System.Windows.Automation.ToggleState]::On})){
  $view=Fresh-Model;$currentOptions=@(foreach($panel in $view.panels){$panel.tiles|Where-Object {$_.control.kind-eq'tool_options'-and$_.id-eq$options[0].id}})
  if($currentOptions.Count-ne1-or$null-eq$currentOptions[0].control.style.($setting.property)){throw 'Current ToolOptions style schema unavailable'}
  if($currentOptions[0].control.style.($setting.property)){
   $more=Control ('toolbar-more-'+$options[0].id) -Arranged
   if($more.Current.ProcessId-ne$review.Id-or!$more.Current.IsEnabled){throw 'ToolOptions context target is not an enabled owned control'}
   $more.SetFocus();Wait-Until {$more.Current.HasKeyboardFocus} 'ToolOptions context target did not own keyboard focus' 8
   [CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x10),0x79)
   $caption=Catalog-Text $view.windows_active_tag $setting.message 'workspace'
   $menu=Control $caption -Name -Type ([System.Windows.Automation.ControlType]::MenuItem) -Arranged
   if($menu.Current.ProcessId-ne$review.Id-or!$menu.Current.IsEnabled){throw 'ToolOptions style action is not an enabled owned menu item'}
   $toggle=$menu.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
   if($toggle.Current.ToggleState-ne$setting.checked){throw 'ToolOptions native check does not match the published style'}
   $toggle.Toggle()
   Wait-Until {$v=Model;$tile=@(foreach($panel in $v.panels){$panel.tiles|Where-Object {$_.control.kind-eq'tool_options'-and$_.id-eq$options[0].id}});$tile.Count-eq1-and$tile[0].control.style.($setting.property)-eq$false} 'ToolOptions native style action did not acknowledge compact settings' 8
   Wait-Until {!(Find $caption -Name -Type ([System.Windows.Automation.ControlType]::MenuItem) -Visible)} 'ToolOptions style menu did not close' 8
  }
 }
 $compact=Fresh-Model;$compactOptions=@(foreach($panel in $compact.panels){$panel.tiles|Where-Object {$_.control.kind-eq'tool_options'-and$_.id-eq$options[0].id}})
 if($compactOptions.Count-ne1-or$compactOptions[0].control.style.text-ne$false-or$compactOptions[0].control.style.sliders-ne$false){throw 'Grouped toolbar prerequisite requires acknowledged Icons without Sliders'}
 $grouped=@($compact.state.tool_settings|Where-Object {$_.group_id-and$_.group-and$_.numeric.kind-eq'slider'-and(Find ('toolbar-setting-'+$_.id) -Visible)})
 if(!$grouped.Count){throw 'No grouped numeric slider in the arranged inline ToolOptions fields'}
 $field=$grouped[0];$fieldId=$field.id;$groupId=$field.group_id;$inlineId='toolbar-setting-'+$fieldId;$drawerId='tool-setting-'+$fieldId
 if($null-eq$field.value-or$field.value-lt$field.numeric.min-or$field.value-gt$field.numeric.max-or$field.numeric.scale-le0-or!$field.numeric.unit){throw 'Actual grouped numeric prerequisite absent'}
 $drawerValue=([double]$field.value*[double]$field.numeric.scale).ToString(('0.'+('#'*[Math]::Max(1,[int]$field.numeric.digits))),[Globalization.CultureInfo]::InvariantCulture)
 $entry=Control $inlineId -Arranged;$inlineCurrent=$entry.Current
 if($inlineCurrent.ProcessId-ne$review.Id){throw 'Arranged inline grouped field belongs to another process'}
 $setup=[ordered]@{preset=$compact.state.brush.preset;settings=@($compact.state.tool_settings.id);tool_options_id=$options[0].id;style=$compactOptions[0].control.style;pencil_runtime=($pencilTile.GetRuntimeId()-join':');field_id=$fieldId;group_id=$groupId;field_runtime=($entry.GetRuntimeId()-join':');field_bounds=$inlineCurrent.BoundingRectangle.ToString();field_offscreen=$inlineCurrent.IsOffscreen;field_process=$inlineCurrent.ProcessId;inline_fit='actual mandatory Arranged predicate passed; no assumed width'}
 $setupPath=Join-Path $run 'grouped-toolbar-prerequisites.json';$setupTemporary=$setupPath+'.tmp-'+[guid]::NewGuid().ToString('N')
 [IO.File]::WriteAllText($setupTemporary,($setup|ConvertTo-Json -Depth 10),[Text.UTF8Encoding]::new($false));[IO.File]::Move($setupTemporary,$setupPath)
 Select-Draft $entry $numericDraft
 $toolbarIdentity=$entry.GetRuntimeId()-join':';$toolbarSelection=Selection $entry
 Invoke-Id ('toolbar-more-'+$options[0].id)
 Wait-Until {$v=Model;$v.state.customization.drawer-and(Find 'tool-drawer' -Visible)} 'ToolOptions did not open its original overflow drawer' 8
 $drawer=Control 'tool-drawer';$popupIdentity=$drawer.GetRuntimeId()-join':'
 $drawerEntry=Control $drawerId -Within $drawer
 $drawerEntry.SetFocus();Wait-Until {$drawerEntry.Current.HasKeyboardFocus -and (Value $drawerEntry) -ceq $drawerValue} 'Grouped numeric editor did not own its current edit value'
 Select-Draft $drawerEntry $numericDraft
 $drawerIdentity=$drawerEntry.GetRuntimeId()-join':';$drawerSelection=Selection $drawerEntry
 $base=Fresh-Model;$document=$base.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$base.windows_gpu_generation;$brush=$base.state.brush|ConvertTo-Json -Depth 12 -Compress
 $schema=@($base.state.tool_settings|ForEach-Object{[ordered]@{id=$_.id;group_id=$_.group_id;numeric=$_.numeric;value=$_.value}})|ConvertTo-Json -Depth 12 -Compress
 $originalGroup=@($base.state.tool_settings|Where-Object id -eq $fieldId)[0].group;$languageState=@{group_changed=$false};$records=[Collections.Generic.List[object]]::new()
 Surface-Languages 'retained-grouped-toolbar-draft-and-overflow' {
  $v=Fresh-Model $targetWindow $choice.tag;$f=@($v.state.tool_settings|Where-Object id -eq $fieldId)[0]
  if(($v.state.document_file|ConvertTo-Json -Depth 20 -Compress)-cne$document-or$v.windows_gpu_generation-ne$gpu-or($v.state.brush|ConvertTo-Json -Depth 12 -Compress)-cne$brush){throw 'Language changed authored history, brush values or GPU owner'}
  if((@($v.state.tool_settings|ForEach-Object{[ordered]@{id=$_.id;group_id=$_.group_id;numeric=$_.numeric;value=$_.value}})|ConvertTo-Json -Depth 12 -Compress)-cne$schema){throw 'Language changed stable tool settings schema or values'}
  $toolbar=Control $inlineId;$popup=Control 'tool-drawer';$edit=Control $drawerId -Within $popup
  if(($toolbar.GetRuntimeId()-join':')-cne$toolbarIdentity-or(Value $toolbar)-cne$numericDraft-or(Selection $toolbar)-cne$toolbarSelection){throw 'Language rebuilt dirty toolbar numeric field or lost its draft/selection'}
  if(($popup.GetRuntimeId()-join':')-cne$popupIdentity-or$popup.Current.IsOffscreen-or!$v.state.customization.drawer){throw 'Language closed or replaced the actual overflow popup'}
  if(($edit.GetRuntimeId()-join':')-cne$drawerIdentity-or(Value $edit)-cne$numericDraft-or(Selection $edit)-cne$drawerSelection-or!$edit.Current.HasKeyboardFocus){throw 'Language rebuilt grouped popup editor or lost draft/selection/focus'}
  $expected=(Catalog-Text $choice.tag 'numeric-edit-label' 'common').Replace('{ $label }',$f.label)
  if($edit.Current.Name-cne$expected-or$toolbar.Current.Name-cne$expected){throw 'Retained grouped numeric controls did not use current shared localized copy'}
  $heading=Find $f.group -Name -Within $popup -Type ([System.Windows.Automation.ControlType]::Text)
  if(!$heading-or$heading.Current.ProcessId-ne$review.Id-or$f.group_id-ne$groupId){throw 'Grouped popup heading does not match shared current stablegroup/currentcopy'}
  if($f.group-cne$originalGroup){$languageState.group_changed=$true}
  $records.Add(@{tag=$choice.tag;field_id=$fieldId;group_id=$f.group_id;group_caption=$f.group;toolbar_runtime=$toolbarIdentity;popup_runtime=$popupIdentity;popup_edit_runtime=$drawerIdentity;draft=$numericDraft;focus=$edit.Current.HasKeyboardFocus})
 } -Window $targetWindow
 if(!$languageState.group_changed){throw 'No actual localized group caption change observed'}
 $records|ConvertTo-Json -Depth 8|Set-Content -LiteralPath (Join-Path $run 'grouped-toolbar-language-proof.json') -Encoding UTF8
 $cancelEntry=Control $drawerId -Within (Control 'tool-drawer');$cancelEntry.SetFocus()
 Wait-Until {$cancelEntry.Current.HasKeyboardFocus -and (Value $cancelEntry) -ceq $numericDraft -and ($cancelEntry.GetRuntimeId()-join':') -ceq $drawerIdentity} 'Grouped numeric draft did not acknowledge cleanup focus' 8
 Key 27
 Wait-Until {$entry=Find $drawerId -Within (Control 'tool-drawer');$entry -and $entry.Current.HasKeyboardFocus -and (Value $entry) -ceq $drawerValue -and (Model).state.customization.drawer} 'Escape did not cancel only the focused numeric draft' 8
 $cancelled=Fresh-Model
 if(($cancelled.state.document_file|ConvertTo-Json -Depth 20 -Compress)-cne$document-or$cancelled.windows_gpu_generation-ne$gpu-or($cancelled.state.brush|ConvertTo-Json -Depth 12 -Compress)-cne$brush-or(@($cancelled.state.tool_settings|ForEach-Object{[ordered]@{id=$_.id;group_id=$_.group_id;numeric=$_.numeric;value=$_.value}})|ConvertTo-Json -Depth 12 -Compress)-cne$schema){throw 'Numeric cancellation changed authored state or tool settings'}
 Focus-Canvas;Key 27
 Wait-Until {$null-eq(Model).state.customization.drawer} 'Escape did not close grouped ToolOptions drawer' 8
}

function Tool-Surfaces{
 Toolbar-GroupedLanguageSurface
 Use-Window $first
 Search-Command 'transform' 'scale_rotate'
 Copy-Panel 'tool_settings' 'tool-setting-transform_x'
 Wait-Until {$view=Model;$view -and $view.state.layer_tools.tool -eq 'transform' -and (Find 'tool-setting-transform_x') -and (Find 'tool-choice-transform-reference')} 'Transform did not expose retained native position and anchor controls' 30
 $subtools=@((Fresh-Model).state.tool_set.subtools);$tooltipIndex=-1;for($i=0;$i -lt $subtools.Count;$i++){if($subtools[$i].enabled -and !$subtools[$i].disabled_reason){$tooltipIndex=$i;break}}
 if($tooltipIndex -lt 0){throw 'Tool Set tooltip fixture requires an enabled leaf choice with no disabled reason'}
 $tooltipId='tool-subtool-'+$tooltipIndex;Copy-Panel 'brushes' $tooltipId;$tooltipControl=Control $tooltipId -Arranged;$tooltipIdentity=$tooltipControl.GetRuntimeId() -join ':'
 $baseline=Fresh-Model;$tooltipAction=$baseline.state.tool_set.subtools[$tooltipIndex].action|ConvertTo-Json -Depth 20 -Compress;$tooltipDocument=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$tooltipGpu=$baseline.windows_gpu_generation
 if($tooltipControl.Current.HelpText -ne [string]$baseline.state.tool_set.subtools[$tooltipIndex].disabled_reason){throw 'Tool Set tooltip target exposed unrelated accessibility help'}
 $away=(Control 'drawing-canvas' -Arranged).Current.BoundingRectangle
 Focus-Canvas;$area=(Fresh-Model).state.camera.work_area
 [CapyRowPointer]::Hover([int]($away.Left+$area[0]+$area[2]/2),[int]($away.Top+$area[1]+$area[3]/2))
 Wait-Until {@(Capy-Tooltips $review.Id).Count -eq 0} 'Previous tooltip did not retire before keyboard-only Tool Set copy acceptance'
 Focus-Keyboard $tooltipControl
 Wait-Until {$tips=@(Capy-Tooltips $review.Id);$tips.Count -eq 1 -and $tips[0].Current.Name -eq $baseline.state.tool_set.subtools[$tooltipIndex].label} 'Tool Set initial keyboard tooltip is not its exact source caption' 10
 Focus-Canvas;Wait-Until {@(Capy-Tooltips $review.Id).Count -eq 0} 'Initial Tool Set keyboard tooltip did not retire'
 Surface-Languages 'retained-toolset-keyboard-tooltip' {
  $view=Fresh-Model $first $choice.tag;$item=$view.state.tool_set.subtools[$tooltipIndex];$control=Control $tooltipId -Arranged
  if(!$item.enabled -or $item.disabled_reason -or $control.Current.HelpText -ne [string]$item.disabled_reason -or ($item.action|ConvertTo-Json -Depth 20 -Compress) -ne $tooltipAction -or ($control.GetRuntimeId() -join ':') -ne $tooltipIdentity){throw 'Tool Set tooltip target/action/reason changed during copy publication'}
  Focus-Keyboard $control
  Wait-Until {$tips=@(Capy-Tooltips $review.Id);$tips.Count -eq 1 -and $tips[0].Current.Name -eq $item.label} 'Retained keyboard Tool Set tooltip kept an earlier exact caption' 10
  Focus-Canvas;Wait-Until {@(Capy-Tooltips $review.Id).Count -eq 0} 'Retained Tool Set keyboard tooltip did not retire'
  $view=Fresh-Model $first $choice.tag;if(($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $tooltipDocument -or $view.windows_gpu_generation -ne $tooltipGpu){throw 'Tool Set tooltip copy acceptance changed document/GPU ownership'}
 }
 Property-Panel 'tool_settings'
 $entry=Control 'tool-setting-transform_x' -Arranged;Select-Draft $entry $numericDraft
 $baseline=Fresh-Model;$document=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$baseline.windows_gpu_generation
 $settings=@($baseline.state.tool_settings|ForEach-Object {@{id=$_.id;value=$_.value}})|ConvertTo-Json -Depth 8 -Compress
 $extras=@($baseline.state.tool_extra|ForEach-Object {@{id=$_.Choice.id;items=@($_.Choice.items|ForEach-Object {@{action=$_.action;selected=$_.selected}})}})|ConvertTo-Json -Depth 12 -Compress
 $ids=@('tool-setting-transform_x','tool-setting-transform_y','tool-choice-transform-reference','tool-action-cancel_transform')
 foreach($i in 0..8){$ids+=('tool-choice-transform-reference-'+$i)}
 foreach($kind in @('groups','subtools')){for($i=0;$i -lt @($baseline.state.tool_set.$kind).Count;$i++){$ids+=($(if($kind -eq 'groups'){'tool-group-'}else{'tool-subtool-'})+$i)}}
 $identities=Native-Identities $ids
 Surface-Languages 'retained-transform-position-anchor' {
  $view=Fresh-Model $first $choice.tag;Check-Identities $identities
  $currentSettings=@($view.state.tool_settings|ForEach-Object {@{id=$_.id;value=$_.value}})|ConvertTo-Json -Depth 8 -Compress
  $currentExtras=@($view.state.tool_extra|ForEach-Object {@{id=$_.Choice.id;items=@($_.Choice.items|ForEach-Object {@{action=$_.action;selected=$_.selected}})}})|ConvertTo-Json -Depth 12 -Compress
  if(($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu -or $currentSettings -ne $settings -or $currentExtras -ne $extras){throw 'Locale publication changed raw transform coordinates, reference selection, document history or GPU owner'}
  $field=@($view.state.tool_settings|Where-Object id -eq 'transform_x')[0];$current=Control 'tool-setting-transform_x'
  if((Value $current) -ne $numericDraft -or (Selection $current) -ne $numericDraft -or $current.Current.Name -ne (Catalog-Text $choice.tag 'numeric-edit-label' 'common').Replace('{ $label }',$field.label)){throw 'Transform numeric editor lost its selected literal draft, identity or current caption'}
  $anchor=@($view.state.tool_extra|Where-Object {$_.Choice.id -eq 'transform-reference'})[0].Choice
  if((Control 'tool-choice-transform-reference').Current.Name -ne $anchor.label){throw 'Retained transform anchor grid caption stayed in an earlier language'}
  foreach($i in 0..8){$cell=Control ('tool-choice-transform-reference-'+$i);$item=$anchor.items[$i]
   $status=if($item.selected){(Catalog-Text $choice.tag 'native-search-selected' 'common')}else{''}
   if($cell.Current.Name -ne $item.label -or $cell.Current.ItemStatus -ne $status){throw 'Retained transform anchor cell lost its current caption or raw selection status'}
  }
  foreach($kind in @('groups','subtools')){for($i=0;$i -lt @($view.state.tool_set.$kind).Count;$i++){
   $item=$view.state.tool_set.$kind[$i];$control=Control ($(if($kind -eq 'groups'){'tool-group-'}else{'tool-subtool-'})+$i)
   $status=if($item.selected){(Catalog-Text $choice.tag 'native-search-selected' 'common')}else{''}
   if($control.Current.Name -ne $item.label -or $control.Current.ItemStatus -ne $status){throw 'Retained tool-set button caption or selection status stayed in an earlier language'}
  }}
  $cancel=@($view.state.commands|Where-Object id -eq 'cancel_transform')[0]
  if((Control 'tool-action-cancel_transform').Current.Name -ne $cancel.label){throw 'Retained transform action caption stayed in an earlier language'}
 }
 (Control 'tool-setting-transform_x').SetFocus();Key 27
 Invoke-Id 'tool-action-cancel_transform'
 Wait-Until {$view=Model;$view -and $view.state.layer_tools.tool -ne 'transform' -and @($view.state.tool_actions|Where-Object command -eq 'cancel_transform').Count -eq 0} 'Transform cancellation did not leave the retained draft' 30
 if(((Fresh-Model).state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document){throw 'Cancelling the uncommitted transform draft changed document history'}
 Search-Command 'Tonal range' 'tonal_select'
 Wait-Until {$view=Model;$view -and @($view.state.tool_extra|Where-Object {$_.Choice.id -eq 'tonal-tones'}).Count -eq 1 -and (Find 'tool-choice-tonal-tones-0')} 'Tonal action did not publish its current native choices' 30
 $tones=@((Fresh-Model).state.tool_extra|Where-Object {$_.Choice.id -eq 'tonal-tones'})[0].Choice;$custom=-1
 for($i=0;$i -lt $tones.items.Count;$i++){if($tones.items[$i].icon -eq 'tonal-custom'){$custom=$i;break}}
 if($custom -lt 0){throw 'Shared tonal choices did not offer their semantic Custom item'}
 Invoke-Id ('tool-choice-tonal-tones-'+$custom)
 Wait-Until {(Find 'tool-setting-tonal_lower') -and (Find 'tool-setting-tonal_upper') -and (Find 'tool-setting-range')} 'Tonal tool did not expose its retained native range' 30
 $lower=Control 'tool-setting-tonal_lower' -Arranged;Select-Draft $lower $numericDraft
 $baseline=Fresh-Model;$document=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$baseline.windows_gpu_generation
 $bounds=@($baseline.state.tool_settings|Where-Object {$_.id -in @('tonal_lower','tonal_upper')}|ForEach-Object {@{id=$_.id;value=$_.value}})|ConvertTo-Json -Depth 8 -Compress
 $upperText=Value (Control 'tool-setting-tonal_upper');$identities=Native-Identities @('tool-setting-tonal_lower','tool-setting-tonal_upper','tool-setting-range','tool-setting-range-track')
 Surface-Languages 'retained-tonal-range' {
  $view=Fresh-Model $first $choice.tag;Check-Identities $identities
  $currentBounds=@($view.state.tool_settings|Where-Object {$_.id -in @('tonal_lower','tonal_upper')}|ForEach-Object {@{id=$_.id;value=$_.value}})|ConvertTo-Json -Depth 8 -Compress
  if(($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu -or $currentBounds -ne $bounds -or (Value (Control 'tool-setting-tonal_lower')) -ne $numericDraft -or (Selection (Control 'tool-setting-tonal_lower')) -ne $numericDraft -or (Value (Control 'tool-setting-tonal_upper')) -ne $upperText){throw 'Locale publication changed the retained tonal range values, pending draft/selection or document/GPU owner'}
  $hint=Catalog-Text $choice.tag 'toolbar-range-in-stops-relative-to-reference-white-0' 'toolbar'
  foreach($id in @('tool-setting-range','tool-setting-range-track')){if((Control $id).Current.Name -ne $hint){throw 'Retained tonal range caption stayed in an earlier language'}}
  foreach($id in @('tonal_lower','tonal_upper')){$field=@($view.state.tool_settings|Where-Object id -eq $id)[0];$expected=(Catalog-Text $choice.tag 'numeric-edit-label' 'common').Replace('{ $label }',($field.label+' — '+$hint));if((Control ('tool-setting-'+$id)).Current.Name -ne $expected){throw 'Retained tonal numeric accessibility caption stayed in an earlier language'}}
 }
 (Control 'tool-setting-tonal_lower').SetFocus();Key 27
 $priorTool=(Fresh-Model).state.layer_tools.tool|ConvertTo-Json -Depth 8 -Compress
 Search-Command 'Eyedropper' 'eyedropper'
 Wait-Until {$view=Model;$view -and $view.state.layer_tools.tool -in @('pick_visible','pick_layer') -and (Find 'picker-setting-source') -and (Find 'picker-setting-size')} 'Sampler did not expose its native choices' 30
 $baseline=Fresh-Model;$document=$baseline.state.document_file|ConvertTo-Json -Depth 20 -Compress;$gpu=$baseline.windows_gpu_generation;$picker=$baseline.state.color_picker
 foreach($choice in $seen){
  Use-Window $second
  Wait-Until {$view=Model $first;$view -and ($view.state.layer_tools.tool|ConvertTo-Json -Depth 8 -Compress) -eq $priorTool} 'Normal Preferences activation did not restore the prior tool before locale publication' 30
  $blur=Fresh-Model $first
  if(($blur.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $blur.windows_gpu_generation -ne $gpu -or $blur.state.color_picker.layer -ne $picker.layer -or $blur.state.color_picker.sample_width -ne $picker.sample_width){throw 'Expected picker Blur changed raw choices or document/GPU ownership'}
  Language-Choice $choice.index|Out-Null
  Wait-Until {(Model $first).windows_active_tag -eq $choice.tag} 'Sampler window did not adopt the current language' 30
  Use-Window $first
  $published=Fresh-Model $first $choice.tag
  if(($published.state.layer_tools.tool|ConvertTo-Json -Depth 8 -Compress) -ne $priorTool){throw 'Locale publication changed the explicitly restored prior tool'}
  Search-Command 'Eyedropper' 'eyedropper'
  Wait-Until {$view=Model;$view -and $view.windows_active_tag -eq $choice.tag -and $view.state.layer_tools.tool -in @('pick_visible','pick_layer') -and (Find 'picker-setting-source') -and (Find 'picker-setting-size')} 'Sampler did not reenter through its native command' 30
  $view=Fresh-Model $first $choice.tag;$current=$view.state.color_picker
  if(($view.state.document_file|ConvertTo-Json -Depth 20 -Compress) -ne $document -or $view.windows_gpu_generation -ne $gpu -or $current.layer -ne $picker.layer -or $current.sample_width -ne $picker.sample_width){throw 'Picker reentry after locale publication changed raw choices or document/GPU ownership'}
  $source=Control 'picker-setting-source';$size=Control 'picker-setting-size'
  $sourceText=Catalog-Text $choice.tag $(if($current.layer){'toolbar-selected-layer'}else{'toolbar-visible-color'}) 'toolbar'
  $sizeId=switch([int]$current.sample_width){1{'toolbar-single-pixel'}5{'toolbar-5-px-circle'}15{'toolbar-15-px-circle'}51{'toolbar-51-px-circle'}101{'toolbar-101-px-circle'}default{throw 'Unexpected shared sampler size'}}
  $sizeText=Catalog-Text $choice.tag $sizeId 'toolbar'
  if($source.Current.Name -ne (Catalog-Text $choice.tag 'toolbar-source' 'toolbar') -or $size.Current.Name -ne (Catalog-Text $choice.tag 'toolbar-sample-size' 'toolbar') -or (Selected-Option $source).Current.Name -ne $sourceText -or (Selected-Option $size).Current.Name -ne $sizeText){throw 'Native sampler option did not use its current canonical caption'}
  Check-VisibleText 'picker-setting-source' $sourceText;Check-VisibleText 'picker-setting-size' $sizeText
  Capture-Window $first ($choice.tag+'-sampler-after-switch')
 }
 Search-Command 'Pen' 'pen'
}

function Notice-CachedDescendants($Node){
 foreach($child in $Node.CachedChildren){[pscustomobject]@{Element=$child;Current=$child.Cached};Notice-CachedDescendants $child}
}
function Notice-ActionColors($Bitmap,$WindowBounds,$Offers,$Layout,$Palette,[double]$Density){
 $nativeColors=@();$glass=@($Palette.glass.panel)
   if($glass.Count-ne4-or@($glass|Where-Object {[double]::IsNaN($_)-or[double]::IsInfinity($_)-or$_-lt0-or$_-gt1}).Count){throw 'The notice panel did not publish valid unit RGBA'}
   $rgba=@($glass|ForEach-Object {[int][Math]::Round($_*255,0,[MidpointRounding]::AwayFromZero)})
   $minimum=@(0..2|ForEach-Object {[int][Math]::Floor($rgba[$_]*$rgba[3]/255.)});$maximum=@(0..2|ForEach-Object {[int][Math]::Ceiling($rgba[$_]*$rgba[3]/255.+255-$rgba[3])})
   foreach($offer in $Offers){
    $box=@($Layout.actions|Where-Object id -eq $offer.id)[0].bounds
    $expected=if($offer.accent){[Drawing.ColorTranslator]::FromHtml($Palette.accent).ToArgb()}else{@{rgba=$rgba;minimum=$minimum;maximum=$maximum}}
    $point=@([int]($box.Left+6*$Density),[int]($box.Y+$box.Height/2))
    $pixel=$Bitmap.GetPixel($point[0]-[int]$WindowBounds.X,$point[1]-[int]$WindowBounds.Y)
    $valid=$pixel.A-eq255
    if($offer.accent){$valid=$valid-and$pixel.ToArgb()-eq$expected}else{$channels=@([int]$pixel.R,[int]$pixel.G,[int]$pixel.B);foreach($i in 0..2){$valid=$valid-and$channels[$i]-ge$minimum[$i]-and$channels[$i]-le$maximum[$i]}}
    if(!$valid){return @{valid=$false;message=("The retained notice action $($offer.id) sampled ARGB $($pixel.ToArgb()) outside its shared fill: "+($expected|ConvertTo-Json -Compress))}}
    $nativeColors+=@{id=$offer.id;accent=$offer.accent;point=$point;pixel=$pixel.ToArgb();expected=$expected}
   }
 @{valid=$true;colors=$nativeColors}
}
function Notice-Painted($Node,$Cache,$Owner,$Offers,$Palette,[double]$Density){
 $frame=$Node.GetUpdatedCache($Cache);$bounds=$frame.Cached.BoundingRectangle;$window=$Owner.Current.BoundingRectangle
 if(!$window.Contains($bounds)){return $false}
 $parts=@(Notice-CachedDescendants $frame);$actions=@()
 foreach($offer in $Offers){
  $control=@($parts|Where-Object {$_.Current.AutomationId -eq 'canvas-notice-action-'+$offer.id -and (Test-CapySearchItem $_ $Owner $review.Id)})[0]
  if(!$control -or !$bounds.Contains($control.Current.BoundingRectangle)){return $false}
  $actions+=@{id=$offer.id;bounds=$control.Current.BoundingRectangle}
 }
 $bitmap=[Drawing.Bitmap]::new([int]$window.Width,[int]$window.Height);$graphics=[Drawing.Graphics]::FromImage($bitmap)
 try{$graphics.CopyFromScreen([int]$window.X,[int]$window.Y,0,0,$bitmap.Size);(Notice-ActionColors $bitmap $window $Offers @{actions=$actions} $Palette $Density).valid}finally{$graphics.Dispose();$bitmap.Dispose()}
}
function Notice-Surface{
 Use-Window $second
 if(!(Model).preferences){Menu-Command 'edit' 'settings'}
 Invoke-Id 'preference-page-appearance'
 $japanese=1+[Array]::IndexOf($shippedTags,'ja')
 if($japanese -lt 1){throw 'The registered Japanese locale is missing'}
 Language-Choice $japanese|Out-Null
 Wait-Until {(Model $first).windows_active_tag -eq 'ja'} 'Notice owner did not complete Japanese preparation' 30
 Language-Choice 1|Out-Null
 Wait-Until {(Model $first).windows_active_tag -eq 'en'} 'Notice owner did not restore the English baseline' 30
 $settingsRoot=$root
 Use-Window $first
 $drawingRoot=$root
 Menu-Command 'file' 'open_document'
 Choose-Path (Join-Path $repo 'crates/layer-core/tests/fixtures/shared-image-f64-builtin.capy')
 Wait-Canvas {@((Model).state.layers|Where-Object object).Count -eq 3 -and (Model).brush_ready} 'The notice image fixture did not prepare' 90
 $drawingWindow=$drawingRoot.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern);$settingsWindow=$settingsRoot.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern)
 $drawingPlacement=$drawingRoot.GetCurrentPattern([System.Windows.Automation.TransformPattern]::Pattern);$settingsPlacement=$settingsRoot.GetCurrentPattern([System.Windows.Automation.TransformPattern]::Pattern)
 $drawingWindow.SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Normal);Resize-Window $first 1280 950;$drawingPlacement.Move(0,0)
 $settingsWindow.SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Normal);Resize-Window $second 640 950;$settingsPlacement.Move(1280,0)
 Wait-Until {
  $firstBounds=$drawingRoot.Current.BoundingRectangle;$secondBounds=$settingsRoot.Current.BoundingRectangle
  [Math]::Abs($firstBounds.X) -lt 1 -and [Math]::Abs($firstBounds.Y) -lt 1 -and [Math]::Abs($firstBounds.Width-1280) -lt 1 -and [Math]::Abs($firstBounds.Height-950) -lt 1 -and
   [Math]::Abs($secondBounds.X-1280) -lt 1 -and [Math]::Abs($secondBounds.Y) -lt 1 -and [Math]::Abs($secondBounds.Width-640) -lt 1 -and [Math]::Abs($secondBounds.Height-950) -lt 1 -and $firstBounds.Right -le $secondBounds.Left
 } 'The two owned notice windows did not take their exact disjoint screen positions' 15
 Use-Window $first $drawingRoot
 Property-Panel 'layers'
 $layer=@((Model).state.layers|Where-Object object)[0].id
 Invoke-Id "layer-$layer-name"
 Focus-Canvas;Key 66
 Wait-Until {((Model).state.commands|Where-Object id -eq 'brush').selected} 'The brush did not activate for the image refusal'
 Wait-Until {(Model).state.notice} 'Choosing Brush on the image did not explain before any pen contact'
 $noticeFrame=Control 'canvas-notice' -NoPopups
 $noticeCache=[System.Windows.Automation.CacheRequest]::new()
 $noticeCache.AutomationElementMode=[System.Windows.Automation.AutomationElementMode]::None;$noticeCache.TreeScope=[System.Windows.Automation.TreeScope]::Subtree;$noticeCache.TreeFilter=[System.Windows.Automation.Automation]::ControlViewCondition
 foreach($property in [System.Windows.Automation.AutomationElement]::AutomationIdProperty,[System.Windows.Automation.AutomationElement]::NameProperty,[System.Windows.Automation.AutomationElement]::BoundingRectangleProperty,[System.Windows.Automation.AutomationElement]::IsOffscreenProperty,[System.Windows.Automation.AutomationElement]::ProcessIdProperty,[System.Windows.Automation.AutomationElement]::IsEnabledProperty,[System.Windows.Automation.AutomationElement]::HelpTextProperty,[System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.AutomationElement]::RuntimeIdProperty){$noticeCache.Add($property)}
 $rootCache=[System.Windows.Automation.CacheRequest]::new();$rootCache.AutomationElementMode=[System.Windows.Automation.AutomationElementMode]::None;$rootCache.TreeScope=[System.Windows.Automation.TreeScope]::Element
 foreach($property in [System.Windows.Automation.AutomationElement]::NameProperty,[System.Windows.Automation.AutomationElement]::BoundingRectangleProperty,[System.Windows.Automation.AutomationElement]::IsOffscreenProperty,[System.Windows.Automation.AutomationElement]::ProcessIdProperty){$rootCache.Add($property)}
 $move=@((Model).state.commands|Where-Object id -eq 'move')[0];$binding=@($move.bindings|Where-Object {$_.key.Length-eq1})[0]
 if(!$binding){throw 'Move has no native shortcut for the image notice'}
 $modifiers=[uint16[]]@($(if($binding.command){0x11}),$(if($binding.shift){0x10}),$(if($binding.alt){0x12})|Where-Object {$_})
 [CapyRowPointer]::Chord([uint32]$review.Id,$modifiers,[uint16][char]$binding.key.ToUpperInvariant())
 Wait-Until {((Model).state.commands|Where-Object id -eq 'move').selected -and !(Model).state.notice} 'The working Move tool did not clear the immediate image explanation'
 if($NoticeOnly){
 Use-Window $second
 $italian=1+[Array]::IndexOf($shippedTags,'it')
 if($italian -lt 1){throw 'The registered Italian locale is missing'}
 Language-Choice $italian|Out-Null
 Wait-Until {(Model $first).windows_active_tag -eq 'it'} 'The refusal owner did not adopt Italian' 30
 Use-Window $first $drawingRoot
 $refusal=@{view=$null};$original=(Model).windows_tabs.selected
 try{
  Menu-Command 'file' 'new_document'
  Wait-Until {(Model).state.new_drawing -and (Find 'new-drawing-name' -Visible)} 'The refusal drawing dialog did not open'
  if((Model).state.new_drawing.linked){Invoke-Id 'new-drawing-link';Wait-Until {!(Model).state.new_drawing.linked} 'The refusal drawing did not unlink dimensions'}
  New-DrawingPixels 16384 16384
  $depth=@((Model).state.new_drawing.depths|Where-Object value -eq 'F32')[0]
  if(!$depth){throw 'The shared drawing inventory has no F32 depth'}
  Choose-Option 'document-depth' $depth.label;Invoke-Id 'new-drawing-create'
  Wait-Canvas {$view=Model;$view.windows_tabs.selected -ne $original -and !$view.state.new_drawing -and $view.brush_ready -and $view.state.tabs[-1].width -eq 16384 -and $view.state.tabs[-1].height -eq 16384 -and $view.color_panel.document_depth -eq 'F32'} 'The sparse refusal drawing did not prepare' 90
  $expected=Catalog-Text 'it' 'documents-too-large-memory' 'documents'
  Menu-Command 'edit' 'flat_all_areas'
  Wait-Until {
   $view=Model;$frame=Find 'canvas-notice' -Visible -NoPopups;$text=Find 'canvas-notice-text' -Visible -NoPopups
   if(!$view -or $view.windows_active_tag -ne 'it' -or !$view.state.notice -or $view.state.notice.text -ne $expected -or !$frame -or !$text){return $false}
   $bounds=$frame.Current.BoundingRectangle
   if($text.Current.Name -ne $expected -or $bounds.IsEmpty -or !$bounds.Contains($text.Current.BoundingRectangle)){return $false}
   $refusal.view=$view.state.notice;$true
  } 'The refused user action did not show its localized native notice'
  $status=Find 'canvas-status'
  if($status -and !$status.Current.IsOffscreen){throw ('The refused action latched canvas status: '+$status.Current.Name)}
  $refusal.view|ConvertTo-Json -Depth 8|Set-Content (Join-Path $run 'notice-memory-refusal-it.json')
  Capture-Window $first 'notice-memory-refusal-it'
  Focus-Canvas
  [CapyRowPointer]::Chord([uint32]$review.Id,$modifiers,[uint16][char]$binding.key.ToUpperInvariant())
  Wait-Until {((Model).state.commands|Where-Object id -eq 'move').selected -and !(Model).state.notice} 'A valid action did not clear the refusal and update the tool'
  $status=Find 'canvas-status'
  if($status -and !$status.Current.IsOffscreen){throw ('A valid action left canvas status latched: '+$status.Current.Name)}
 }finally{
  if((Model).state.new_drawing){Invoke 'new-drawing-cancel';Wait-Until {!(Model).state.new_drawing} 'The refused drawing dialog did not cancel'}
  if((Model).windows_tabs.selected -ne $original){Menu-Command 'file' 'close_document';Wait-Until {(Model).windows_tabs.selected -eq $original} 'The sparse refusal drawing did not close back to the image fixture'}
 }
 }
 Focus-Canvas;Key 66
 Wait-Until {((Model).state.commands|Where-Object id -eq 'brush').selected -and (Model).state.notice -and (Find 'canvas-notice-action-add_mask' -Within $noticeFrame -Visible)} 'Brush did not restore the immediate image notice'
 $addMask=Control 'canvas-notice-action-add_mask' -Within $noticeFrame;$identities=@{}
 foreach($action in @('add_mask','new_paint_layer','rasterize_layer')){
  $control=if($action -eq 'add_mask'){$addMask}else{Control ('canvas-notice-action-'+$action) -Within $noticeFrame}
  $identities[$action]=$control.GetRuntimeId() -join ':'
 }
 $caseIndex=0;$wide=@{height=$null;copy=$null}
 foreach($locked in @($false,$true,$false)){
  $caseIndex++;$caseName=('{0:D2}-{1}' -f $caseIndex,$(if($locked){'narrow-locked'}else{'wide-unlocked'}))
  Use-Window $second;Language-Choice 1|Out-Null
  $languageControl=Control 'preference-choice-language';$languageDropdown=$languageControl.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern);$languageDropdown.Expand()
  $japaneseName=(Language-Row).kind.options[$japanese]
  $languageSelection=(Control $japaneseName -Name -Type ([System.Windows.Automation.ControlType]::ListItem)).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
  $languageDropdown.Collapse();$preparedLanguage=@{dropdown=$languageDropdown;selection=$languageSelection}
  Wait-Until {(Model $first).windows_active_tag -eq 'en'} 'The image window did not return to English'
  Use-Window $first
  if($locked){
   Resize-Window $first 1280 950
   $narrowBaseline=Fresh-Model;$narrowDensity=[CapyRowPointer]::GetDpiForWindow([IntPtr]$first.hwnd)/96.
   if($narrowBaseline.layout.work_area.width-le0-or$narrowBaseline.layout.viewport[0]-le0){throw 'The notice resize baseline has no acknowledged work area'}
   $narrowWidth=[int][Math]::Ceiling($root.Current.BoundingRectangle.Width-($narrowBaseline.layout.notice.max_width-576)*$narrowDensity)
   Resize-Window $first $narrowWidth 950
  }else{
   Resize-Window $first 1280 950
  }
  $drawingPlacement.Move(0,0)
  Wait-Until {$box=$drawingRoot.Current.BoundingRectangle;[Math]::Abs($box.X) -lt 1 -and [Math]::Abs($box.Y) -lt 1 -and [Math]::Abs($box.Height-950) -lt 1 -and $box.Right -le $settingsRoot.Current.BoundingRectangle.Left} 'The notice owner did not retain its unobscured screen position' 15
  Focus-Canvas
  $null=Control 'drawing-canvas' -Arranged
  $geometry=@{bounds=$null;camera=$null;work=$null;view=$null}
  Wait-Until {
   $view=Model;$canvas=Find 'drawing-canvas' -Visible
   if(!$view -or !$canvas -or !$view.state.camera -or !$view.layout.work_area){return $false}
   $bounds=$canvas.Current.BoundingRectangle;$camera=$view.state.camera;$layout=$view.layout;$work=$layout.work_area
   if($bounds.IsEmpty -or $bounds.Width -le 0 -or $bounds.Height -le 0 -or $work.width -le 0 -or $work.height -le 0){return $false}
   $density=[CapyRowPointer]::GetDpiForWindow([IntPtr]$first.hwnd)/96.
   $size=@($bounds.Width,$bounds.Height);$area=@($work.x,$work.y,$work.width,$work.height)
   foreach($axis in 0,1){if([Math]::Abs($camera.viewport[$axis]-$size[$axis]) -gt 1 -or [Math]::Abs($layout.viewport[$axis]*$density-$size[$axis]) -gt 1){return $false}}
   foreach($axis in 0,1,2,3){if([Math]::Abs($camera.work_area[$axis]-$area[$axis]*$density) -gt 1){return $false}}
   $geometry.bounds=$bounds;$geometry.camera=$camera;$geometry.work=$work;$geometry.view=$view;$true
  } 'The notice camera and work area did not match the current native canvas' 15
  if($locked -and ($geometry.view.layout.notice.max_width -lt 560 -or $geometry.view.layout.notice.max_width -gt 590)){throw "The notice width does not match its narrow target: $($geometry.view.layout.notice.max_width) DIPs"}
  $bounds=$geometry.bounds;$camera=$geometry.camera
  $header=Control 'title-bar';$physical=@{}
  foreach($part in (@{window=$root.Current.BoundingRectangle;canvas=$bounds;header=$header.Current.BoundingRectangle}).GetEnumerator()){
   $box=$part.Value;$physical[$part.Key]=@{x=$box.X;y=$box.Y;width=$box.Width;height=$box.Height}
  }
  $dpi=[CapyRowPointer]::GetDpiForWindow([IntPtr]$first.hwnd);$view=$geometry.view
  @{case=$caseName;theme=$Theme;utc=[DateTime]::UtcNow.ToString('o');process_id=$review.Id;window_id=$first.id;hwnd=$first.hwnd;dpi=$dpi;density=$dpi/96.;physical_bounds=$physical;
   layout=@{viewport=$view.layout.viewport;work_area=$view.layout.work_area;status=$view.layout.status};camera=$camera;
   header=@{presentation=($header.Current.ItemStatus|ConvertFrom-Json);model=$view.header.model;presentation_height=$view.header_presentation_height;titlebar_insets=$view.titlebar_insets};
   pre_notice_layer_locked=$view.state.layer_tools.editing_layer.locked;expected_locked_after_publication=$locked}|ConvertTo-Json -Depth 30|Set-Content (Join-Path $run ("notice-geometry-$caseName.json"))
  $notice=@{before=$null;bounds=$null;stable=0;height=$null}
  $previousNotice=(Model).state.notice;$previousNoticeId=if($previousNotice){$previousNotice.id}else{$null}
  if($locked){$lockToggle=(Control 'layer-lock').GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)}
  $notice.owner=[pscustomobject]@{Current=$drawingRoot.GetUpdatedCache($rootCache).Cached}
  Key 66
  Wait-Until {
   $view=Model
   if(!$view.state.notice -or $view.state.notice.id -eq $previousNoticeId -or @($view.state.notice.actions).Count -ne 3){return $false}
   $native=[pscustomobject]@{Current=$addMask.GetUpdatedCache($rootCache).Cached}
   if(!(Test-CapySearchItem $native $notice.owner $review.Id)){return $false}
   $notice.before=$view.state.notice;$true
  } 'The image refusal did not publish three visible actions'
  $before=$notice.before;$clock=[Diagnostics.Stopwatch]::StartNew();$timing=@{case=$caseName;published_utc=[DateTime]::UtcNow.ToString('o')}
  if($locked){$lockToggle.Toggle()}
  Use-Window $second $settingsRoot
  Request-Language $japanese $preparedLanguage
  $script:current=$first;$script:root=$drawingRoot
  $bitmap=$null;$graphics=$null;$density=$dpi/96.;$dpi=[CapyWindowApi]::SetThreadDpiAwarenessContext([IntPtr](-4))
  try{
   Wait-Until {
    $frame=[pscustomobject]@{Current=$noticeFrame.GetUpdatedCache($rootCache).Cached}
    if(!(Test-CapySearchItem $frame $notice.owner $review.Id) -or $frame.Current.Name -eq $before.name){return $false}
    $bounds=$frame.Current.BoundingRectangle
    if($notice.bounds -eq $bounds){$notice.stable++}else{$notice.bounds=$bounds;$notice.stable=0}
    $notice.stable -ge 1 -and (Notice-Painted $noticeFrame $noticeCache $notice.owner $before.actions $geometry.view.state.palette $density)
   } 'The retained visible native notice did not adopt its shared text and actions before expiry' 2
   $ownerView=[pscustomobject]@{Current=$drawingRoot.GetUpdatedCache($rootCache).Cached};$nativeFrame=$noticeFrame.GetUpdatedCache($noticeCache)
   $frame=[pscustomobject]@{Element=$nativeFrame;Current=$nativeFrame.Cached};$parts=@(Notice-CachedDescendants $nativeFrame)
   $text=@($parts|Where-Object {$_.Current.AutomationId -eq 'canvas-notice-text' -and (Test-CapySearchItem $_ $ownerView $review.Id)})[0]
   if(!(Test-CapySearchItem $frame $ownerView $review.Id) -or $frame.Current.Name -eq $before.name -or $frame.Current.BoundingRectangle -ne $notice.bounds -or !$text -or $text.Current.Name -eq $before.text){throw 'The retained visible native notice did not adopt its shared text and actions before expiry'}
   foreach($offer in $before.actions){if(!@($parts|Where-Object {$_.Current.AutomationId -eq 'canvas-notice-action-'+$offer.id -and (Test-CapySearchItem $_ $ownerView $review.Id)}).Count){throw 'The image refusal did not publish three visible actions'}}
   $notice.owner=$ownerView;$notice.frame=$frame;$notice.parts=$parts;$notice.text=$text
   $notice.raw=Read-Snapshot (Join-Path $run "ui-state-$($review.Id)-$($first.id).json") -Raw
   $owner=[uint32]0;[CapyRowPointer]::GetWindowThreadProcessId([IntPtr]$first.hwnd,[ref]$owner)|Out-Null
   $timing.capture_guard_start_ms=$clock.Elapsed.TotalMilliseconds;$frame=$notice.frame;$ownerView=$notice.owner;$windowBounds=$ownerView.Current.BoundingRectangle
   $settingsView=$settingsRoot.GetUpdatedCache($rootCache).Cached;$settingsBounds=$settingsView.BoundingRectangle
   $foreground=[CapyRowPointer]::GetForegroundWindow()
   if($owner -ne $review.Id -or $ownerView.Current.ProcessId -ne $review.Id -or $settingsView.ProcessId -ne $review.Id -or $settingsView.IsOffscreen -or $settingsBounds.IsEmpty -or $foreground -ne [IntPtr]$second.hwnd){throw 'The notice capture lost its owned drawing or foreground Settings window'}
   if($windowBounds.Left -lt $settingsBounds.Right -and $settingsBounds.Left -lt $windowBounds.Right -and $windowBounds.Top -lt $settingsBounds.Bottom -and $settingsBounds.Top -lt $windowBounds.Bottom){throw 'The two owned notice windows overlap during capture'}
   $timing.capture_guard_ms=$clock.Elapsed.TotalMilliseconds;$timing.frame_found=[bool]$frame;$timing.window_bounds=$windowBounds.ToString();$timing.frame_bounds=$frame.Current.BoundingRectangle.ToString()
   if(!$windowBounds.Contains($frame.Current.BoundingRectangle)){throw 'The notice is not fully visible in its owned capture window'}
   $bitmap=[Drawing.Bitmap]::new([int]$windowBounds.Width,[int]$windowBounds.Height);$graphics=[Drawing.Graphics]::FromImage($bitmap)
   $graphics.CopyFromScreen([int]$windowBounds.X,[int]$windowBounds.Y,0,0,$bitmap.Size)
   $timing.capture_copy_completed_ms=$clock.Elapsed.TotalMilliseconds
   $candidate=[pscustomobject]@{Current=$noticeFrame.GetUpdatedCache($rootCache).Cached}
   if(!(Test-CapySearchItem $candidate $ownerView $review.Id)){throw 'The notice expired before its composed capture completed'}
   Wait-Until {$currentFrame=$noticeFrame.GetUpdatedCache($rootCache).Cached;$currentFrame.IsOffscreen -or $currentFrame.BoundingRectangle.IsEmpty} 'Relabeling restarted the original notice deadline' 4
   $timing.expired_ms=$clock.Elapsed.TotalMilliseconds
   if($clock.Elapsed.TotalSeconds -gt 4.8){throw "Relabeling extended the notice deadline to $($clock.Elapsed.TotalSeconds) seconds"}
   $view=Model $first $notice.raw
   if(!$view -or $view.windows_active_tag -ne 'ja' -or !$view.state.notice -or $view.state.notice.id -ne $before.id -or $view.state.notice.text -eq $before.text -or $view.state.layer_tools.editing_layer.locked -ne $locked){throw 'Language publication did not retain and relabel the shared notice with its requested layer lock'}
   $updated=$view.state.notice;$notice.palette=$view.state.palette
   if((@($updated.actions.id) -join ',') -ne 'add_mask,new_paint_layer,rasterize_layer'){throw 'The image notice action order changed'}
   foreach($offer in $updated.actions){
    $enabled=!$locked -or $offer.id -eq 'new_paint_layer'
    if($offer.enabled -ne $enabled -or (!$enabled -and !$offer.reason)){throw 'The image notice did not publish the expected locked action availability and reasons'}
   }
   $nativeMatches=& {
    $ownerView=$notice.owner;$frame=$notice.frame;$parts=$notice.parts;$text=$notice.text
    if(!$frame -or !$text -or $text.Current.Name -ne $updated.text -or $frame.Current.Name -ne $updated.name){return $false}
    $bounds=$frame.Current.BoundingRectangle
    $textBounds=$text.Current.BoundingRectangle;$actionBounds=@()
    if(!$bounds.Contains($textBounds)){return $false}
    foreach($offer in $updated.actions){
     $control=@($parts|Where-Object {$_.Current.AutomationId -eq 'canvas-notice-action-'+$offer.id -and (Test-CapySearchItem $_ $ownerView $review.Id)})[0]
     if(!$control){return $false}
     $controlBounds=$control.Current.BoundingRectangle
     if(!$bounds.Contains($controlBounds)){return $false}
     if($locked -or $actualTextScale -gt 1.01){if($controlBounds.Top+1 -lt $textBounds.Bottom){return $false}}
     elseif($controlBounds.Left+1 -lt $textBounds.Right){return $false}
     $actionBounds+=@{id=$offer.id;bounds=$controlBounds}
     if(($control.Element.GetCachedPropertyValue([System.Windows.Automation.AutomationElement]::RuntimeIdProperty) -join ':') -ne $identities[$offer.id]){throw 'Relabeling replaced a retained notice action'}
     if($control.Current.Name -ne $offer.label -or $control.Current.IsEnabled -ne $offer.enabled -or $control.Current.HelpText -ne [string]$offer.reason){return $false}
     $caption=@(Notice-CachedDescendants $control.Element|Where-Object {$_.Current.Name -eq $offer.label -and $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Text -and (Test-CapySearchItem $_ $ownerView $review.Id)})[0]
     if(!$caption){return $false}
     $captionBounds=$caption.Current.BoundingRectangle
     if($caption.Current.Name -ne $offer.label -or $captionBounds.IsEmpty -or $captionBounds.Width -le 0 -or $captionBounds.Height -le 0 -or !$controlBounds.Contains($captionBounds) -or !$bounds.Contains($captionBounds)){return $false}
    }
    $notice.layout=@{frame=$bounds;text=$textBounds;actions=$actionBounds}
    $notice.height=$bounds.Height;$true
   }
   if(!$nativeMatches){throw 'The retained visible native notice did not adopt its shared text and actions before expiry'}
   if(!$locked){
    $density=[CapyRowPointer]::GetDpiForWindow([IntPtr]$first.hwnd)/96.
    $copy=$updated|Select-Object text,actions|ConvertTo-Json -Depth 6 -Compress
    if($null -eq $wide.height){$wide.height=$notice.height/$density;$wide.copy=$copy}
    elseif($copy -ne $wide.copy -or [Math]::Abs($notice.height/$density-$wide.height) -gt 1){throw "The matching wide notice did not return to its original height: expected $($wide.height) DIPs, actual $($notice.height/$density) DIPs"}
   }
   $appName=Catalog-Text 'ja' 'common-app-name' 'common'
   if(!$notice.owner.Current.Name.EndsWith(' · '+$appName)){throw 'The retained window title did not use the current app name'}
   if(!$updated.actions[0].accent -or @($updated.actions|Where-Object accent).Count-ne1){throw 'The localized notice did not mark its first suggested action'}
   $density=[CapyRowPointer]::GetDpiForWindow([IntPtr]$first.hwnd)/96.
   $nativeColors=Notice-ActionColors $bitmap $windowBounds $updated.actions $notice.layout $notice.palette $density
   if(!$nativeColors.valid){throw $nativeColors.message}
   $timing.native_action_colors=$nativeColors.colors
   Wait-Until {$view=Model;$view -and !$view.state.notice} 'The expired native notice did not clear shared state' 4
   $updated|ConvertTo-Json -Depth 6|Set-Content (Join-Path $run ("notice-localized-$caseName.json")) -Encoding UTF8
   $notice.layout|ConvertTo-Json -Depth 6|Set-Content (Join-Path $run ("notice-layout-$caseName.json"))
  }finally{if($graphics){$graphics.Dispose()};if($bitmap){$bitmap.Save((Join-Path $run ("notice-localized-$caseName.png")),[Drawing.Imaging.ImageFormat]::Png);$bitmap.Dispose()};[CapyWindowApi]::SetThreadDpiAwarenessContext($dpi)|Out-Null;$timing.final_ms=$clock.Elapsed.TotalMilliseconds;$timing|ConvertTo-Json -Depth 6|Set-Content (Join-Path $run ("notice-timing-$caseName.json"))}
  Confirm-Language $japanese $japaneseName $second|Out-Null
  if($locked){Use-Window $first $drawingRoot;(Control 'layer-lock').GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle();Wait-Until {!(Model).state.layer_tools.editing_layer.locked} 'The image layer did not unlock'}
 }
}
